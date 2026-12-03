/**
 * État d'un appel pour l'interface : une seule machine à états, pilotée par la
 * signalisation (CallSignaling) et par les connexions WebRTC (CallSession).
 *
 *   idle → starting → outgoing → active → idle     (on appelle)
 *   idle → incoming → joining → active → idle      (on reçoit)
 *
 * Un seul appel à la fois : un appel entrant pendant un appel est refusé (« busy »).
 * Toute fin d'appel (raccroché, refus, délai dépassé, échec) passe par cleanup() :
 * connexions fermées, micro et caméra arrêtés, état remis à zéro.
 */
import { useCallback, useEffect, useRef, useState } from 'preact/hooks';
import { CallSession } from './callSession';
import { captureLocalMedia, MediaAccessError, stopStream } from './media';
import type {
	CallSignaling,
	CallStatus,
	CallType,
	EndReason,
	IncomingCallInfo,
	PeerInfo,
	SignalingEvent,
} from './types';

export type CallPhase = 'idle' | 'starting' | 'outgoing' | 'incoming' | 'joining' | 'active';

export interface CallState {
	phase: CallPhase;
	callId: string | null;
	conversationId: string | null;
	callType: CallType;
	incoming: IncomingCallInfo | null;
	peers: PeerInfo[];
	localStream: MediaStream | null;
	micOn: boolean;
	camOn: boolean;
	status: CallStatus;
	/** Début de la conversation (premier participant connecté), pour la durée affichée. */
	startedAt: number | null;
	/** Problème à afficher à l'utilisateur (micro refusé, serveur injoignable…). */
	error: string;
	/** Information de fin d'appel (« Appel terminé », « Personne n'a répondu »…). */
	notice: string;
}

const IDLE: CallState = {
	phase: 'idle',
	callId: null,
	conversationId: null,
	callType: 'voice',
	incoming: null,
	peers: [],
	localStream: null,
	micOn: true,
	camOn: true,
	status: 'connecting',
	startedAt: null,
	error: '',
	notice: '',
};

/** Sans réponse au bout de ce délai, l'appel sortant (ou entrant) est abandonné. */
const RING_TIMEOUT_MS = 45_000;

const END_NOTICES: Record<EndReason, string> = {
	hangup: 'Appel terminé.',
	rejected: 'Appel refusé.',
	timeout: "Personne n'a répondu.",
	busy: 'Votre correspondant est déjà en appel.',
	disconnected: 'La connexion a été perdue : appel terminé.',
	failed: "La connexion a échoué : l'appel n'a pas pu aboutir.",
};

export interface UseCallOptions {
	signaling: CallSignaling;
	loadIceServers: () => Promise<RTCIceServer[]>;
	/** Vrai tant que le WebSocket du chat est connecté (sinon l'appel affiche « Reconnexion… »). */
	socketOpen: boolean;
	conversationKind: (conversationId: string) => 'private' | 'group' | undefined;
	nameOf: (userId: string) => string;
	/** Appel entrant affiché : l'appelant peut notifier l'utilisateur (onglet en arrière-plan). */
	onIncoming?: (info: IncomingCallInfo) => void;
}

export function useCall(options: UseCallOptions) {
	const [state, setState] = useState<CallState>(IDLE);
	const stateRef = useRef(state);
	const sessionRef = useRef<CallSession | null>(null);
	const ringTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
	const optionsRef = useRef(options);
	optionsRef.current = options;

	const set = useCallback((patch: Partial<CallState>) => {
		stateRef.current = { ...stateRef.current, ...patch };
		setState(stateRef.current);
	}, []);

	const clearRing = () => {
		if (ringTimerRef.current) clearTimeout(ringTimerRef.current);
		ringTimerRef.current = null;
	};

	/** Fin d'appel, quelle qu'en soit la cause : tout est arrêté et remis à zéro. */
	const cleanup = useCallback(
		(patch: Partial<CallState> = {}) => {
			clearRing();
			const session = sessionRef.current;
			sessionRef.current = null;
			if (session) session.close();
			else stopStream(stateRef.current.localStream);
			stateRef.current = { ...IDLE, ...patch };
			setState(stateRef.current);
		},
		[],
	);

	const syncPeers = useCallback(() => {
		const session = sessionRef.current;
		if (!session) return;
		const peers = session.getPeers();
		const patch: Partial<CallState> = { peers };
		if (!stateRef.current.startedAt && peers.some((p) => p.state === 'connected')) {
			patch.startedAt = Date.now();
		}
		set(patch);
	}, [set]);

	const createSession = useCallback(
		async (callId: string, localStream: MediaStream) => {
			const iceServers = await optionsRef.current.loadIceServers();
			const session = new CallSession({
				localStream,
				iceServers,
				receiveVideo: stateRef.current.callType === 'video',
				sendSignal: (to, payload) => optionsRef.current.signaling.signal(callId, to, payload),
				onChange: syncPeers,
				onPeerFailed: (userId) => {
					sessionRef.current?.removePeer(userId);
					if (sessionRef.current && sessionRef.current.getPeers().length === 0) {
						optionsRef.current.signaling.hangup(callId);
						cleanup({ notice: END_NOTICES.failed });
					}
				},
			});
			sessionRef.current = session;
			return session;
		},
		[cleanup, syncPeers],
	);

	const startRingTimeout = (callId: string, onTimeout: () => void) => {
		clearRing();
		ringTimerRef.current = setTimeout(() => {
			if (stateRef.current.callId === callId) onTimeout();
		}, RING_TIMEOUT_MS);
	};

	// --- Actions de l'utilisateur ---------------------------------------------

	const start = useCallback(
		async (conversationId: string, callType: CallType) => {
			if (stateRef.current.phase !== 'idle') return;
			set({ ...IDLE, phase: 'starting', conversationId, callType });
			let stream: MediaStream;
			try {
				stream = await captureLocalMedia(callType);
			} catch (error) {
				cleanup({
					error: error instanceof MediaAccessError ? error.message : "Impossible d'accéder au micro.",
				});
				return;
			}
			set({ localStream: stream, micOn: true, camOn: callType === 'video' });
			try {
				const callId = await optionsRef.current.signaling.invite(conversationId, callType);
				if ((stateRef.current as CallState).phase !== 'starting') {
					// Annulé pendant l'attente.
					optionsRef.current.signaling.hangup(callId);
					return;
				}
				await createSession(callId, stream);
				set({ phase: 'outgoing', callId });
				startRingTimeout(callId, () => {
					optionsRef.current.signaling.hangup(callId);
					cleanup({ notice: END_NOTICES.timeout });
				});
			} catch (error) {
				cleanup({
					error: error instanceof Error ? error.message : "L'appel n'a pas pu être lancé.",
				});
			}
		},
		[cleanup, createSession, set],
	);

	const accept = useCallback(async () => {
		const incoming = stateRef.current.incoming;
		if (stateRef.current.phase !== 'incoming' || !incoming) return;
		set({ error: '' });
		let stream: MediaStream;
		try {
			stream = await captureLocalMedia(incoming.callType);
		} catch (error) {
			// L'appel reste affiché : on peut corriger l'autorisation puis réessayer, ou refuser.
			set({ error: error instanceof MediaAccessError ? error.message : "Impossible d'accéder au micro." });
			return;
		}
		clearRing();
		set({ phase: 'joining', localStream: stream, micOn: true, camOn: incoming.callType === 'video' });
		try {
			await createSession(incoming.callId, stream);
			optionsRef.current.signaling.accept(incoming.callId);
		} catch {
			optionsRef.current.signaling.reject(incoming.callId);
			cleanup({ error: "Impossible de rejoindre l'appel." });
		}
	}, [cleanup, createSession, set]);

	const decline = useCallback(() => {
		const incoming = stateRef.current.incoming;
		if (stateRef.current.phase !== 'incoming' || !incoming) return;
		optionsRef.current.signaling.reject(incoming.callId);
		cleanup();
	}, [cleanup]);

	const hangup = useCallback(() => {
		const { callId, phase } = stateRef.current;
		if (phase === 'idle') return;
		if (phase === 'incoming') return decline();
		if (callId) optionsRef.current.signaling.hangup(callId);
		cleanup();
	}, [cleanup, decline]);

	const toggleMic = useCallback(() => {
		const micOn = !stateRef.current.micOn;
		sessionRef.current?.setMicEnabled(micOn);
		set({ micOn });
	}, [set]);

	const toggleCamera = useCallback(() => {
		const camOn = !stateRef.current.camOn;
		sessionRef.current?.setCameraEnabled(camOn);
		set({ camOn });
	}, [set]);

	const dismissMessage = useCallback(() => {
		if (stateRef.current.phase === 'idle') set({ error: '', notice: '' });
		else set({ error: '' });
	}, [set]);

	// --- Événements de la signalisation ---------------------------------------

	useEffect(() => {
		const { signaling } = options;
		return signaling.subscribe((event: SignalingEvent) => {
			const current = stateRef.current;

			if (event.type === 'incoming') {
				if (current.phase !== 'idle') {
					signaling.reject(event.callId); // déjà en appel : occupé
					return;
				}
				set({
					...IDLE,
					phase: 'incoming',
					callId: event.callId,
					conversationId: event.conversationId,
					callType: event.callType,
					incoming: event,
				});
				startRingTimeout(event.callId, () => cleanup());
				optionsRef.current.onIncoming?.(event);
				return;
			}

			if (event.callId !== current.callId) return; // événement d'un autre appel

			switch (event.type) {
				case 'joined': {
					const session = sessionRef.current;
					if (!session) break;
					set({ phase: 'active' });
					for (const userId of event.participants) void session.connect(userId, true);
					syncPeers();
					break;
				}
				case 'participant-joined': {
					const session = sessionRef.current;
					if (!session) break;
					clearRing();
					set({ phase: 'active' });
					// Le nouvel arrivant nous enverra son offre ; on prépare la connexion.
					void session.connect(event.userId, false).then(syncPeers);
					break;
				}
				case 'participant-left': {
					const session = sessionRef.current;
					if (!session) break;
					session.removePeer(event.userId);
					if (session.getPeers().length === 0 && current.phase === 'active') {
						cleanup({ notice: END_NOTICES.hangup });
					}
					break;
				}
				case 'rejected': {
					const name = optionsRef.current.nameOf(event.userId);
					if (
						current.phase === 'outgoing' &&
						optionsRef.current.conversationKind(current.conversationId ?? '') !== 'group'
					) {
						cleanup({ notice: `${name} a refusé l'appel.` });
					} else {
						set({ notice: `${name} a refusé l'appel.` });
					}
					break;
				}
				case 'ended':
					cleanup({ notice: END_NOTICES[event.reason] });
					break;
				case 'signal':
					void sessionRef.current?.handleSignal(event.fromUserId, event.payload);
					break;
			}
		});
		// Le hook garde un seul abonnement tant que la signalisation ne change pas.
		// eslint-disable-next-line react-hooks/exhaustive-deps
	}, [options.signaling]);

	// Fermeture de l'onglet ou démontage : on raccroche pour libérer micro et caméra.
	useEffect(() => {
		const leave = () => {
			const { callId, phase } = stateRef.current;
			if (callId && phase !== 'idle') {
				if (phase === 'incoming') optionsRef.current.signaling.reject(callId);
				else optionsRef.current.signaling.hangup(callId);
			}
			cleanup();
		};
		window.addEventListener('pagehide', leave);
		return () => {
			window.removeEventListener('pagehide', leave);
			leave();
		};
	}, [cleanup]);

	// Statut affiché : « Reconnexion… » si le WebSocket ou une connexion est coupée.
	const peerStates = state.peers.map((p) => p.state);
	const status: CallStatus =
		state.phase !== 'active' && state.phase !== 'outgoing'
			? 'connecting'
			: !options.socketOpen || peerStates.includes('reconnecting')
				? 'reconnecting'
				: peerStates.includes('connected')
					? 'connected'
					: 'connecting';

	return {
		state: { ...state, status },
		start,
		accept,
		decline,
		hangup,
		toggleMic,
		toggleCamera,
		dismissMessage,
	};
}

export type CallController = ReturnType<typeof useCall>;
