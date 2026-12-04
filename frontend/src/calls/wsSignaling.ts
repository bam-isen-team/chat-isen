/**
 * Signalisation d'appel par le WebSocket du backend (appels 1-à-1).
 * Contrat : doc/backend/websocket-events.md, section « Audio/video calls ».
 *
 *   client → serveur
 *     call:invite  { conversation_id, target_user_id, call_type: 'audio' | 'video' }
 *     call:accept  { call_id }    call:reject { call_id }    call:hangup { call_id, reason?: 'hangup' | 'failed' }
 *     webrtc:offer / webrtc:answer   { call_id, sdp }
 *     webrtc:ice-candidate           { call_id, candidate, sdp_mid, sdp_mline_index }
 *   serveur → client (lifecycle : { type, call: CallRecord }, envoyé aux deux participants)
 *     call:ringing  à l'appelant (tous ses onglets) : l'invitation sonne, donne call.id
 *     call:invite   à l'appelé (tous ses onglets)   : appel entrant
 *     call:accept   aux deux : appel actif (les autres onglets de l'appelé arrêtent de sonner)
 *     call:reject   aux deux : refusé            call:missed  aux deux : sans réponse (30 s)
 *     call:hangup   aux deux : terminé, call.end_reason = hangup | failed | disconnected
 *     webrtc:*      à l'autre participant seulement, avec from_user_id
 *     error         { code, call_id? } : commande refusée (busy, not_supported, invalid_state…)
 *
 * Le serveur ne dit pas à un onglet si c'est lui qui a lancé ou accepté l'appel :
 * l'adaptateur s'en souvient (ownCalls, acceptedCalls) pour traduire call:accept
 * en « joined » (on a accepté ici), « participant-joined » (notre appel a été
 * accepté) ou « answered_elsewhere » (un autre onglet de l'appelé a répondu).
 */
import type { CallFrame, CallRecord, ClientFrame, ServerFrame } from '../api/socket';
import type { CallSignaling, EndReason, SignalingEvent } from './types';

export function isCallFrame(frame: ServerFrame): frame is CallFrame {
	return frame.type.startsWith('call:') || frame.type.startsWith('webrtc:');
}

/** Délai d'attente de call:ringing après call:invite. */
const INVITE_TIMEOUT_MS = 10_000;

/** Messages des erreurs qui refusent une invitation (le serveur n'y joint pas de call_id). */
const INVITE_ERRORS: Record<string, string> = {
	busy: 'Vous ou votre correspondant êtes déjà en appel.',
	not_supported: 'Les appels ne sont possibles que dans une conversation privée à deux.',
	forbidden: "Vous ne pouvez pas appeler dans cette conversation.",
	invalid_request: "L'appel n'a pas pu être lancé (correspondant invalide).",
	invalid_event: "L'appel n'a pas pu être lancé (requête refusée par le serveur).",
	unauthorized: 'Session expirée : reconnectez-vous pour appeler.',
	internal_error: "Le serveur n'a pas pu lancer l'appel : réessayez.",
};

function endReasonOf(call: CallRecord): EndReason {
	switch (call.end_reason) {
		case 'failed':
			return 'failed';
		case 'disconnected':
			return 'disconnected';
		case 'timeout':
			return 'timeout';
		case 'declined':
			return 'rejected';
		default:
			return 'hangup';
	}
}

export function createWsSignaling(send: (frame: ClientFrame) => boolean): {
	signaling: CallSignaling;
	handleFrame: (frame: CallFrame) => void;
	/** Erreur WebSocket : vrai si elle concerne un appel (et ne doit pas s'afficher dans le chat). */
	handleError: (frame: { code: string; call_id?: string }) => boolean;
} {
	const listeners = new Set<(event: SignalingEvent) => void>();
	const emit = (event: SignalingEvent) => listeners.forEach((listener) => listener(event));

	/** Invitation envoyée par cet onglet, en attente de call:ringing ou d'une erreur. */
	let pendingInvite: { resolve: (callId: string) => void; reject: (error: Error) => void } | null = null;
	/** Appels lancés par cet onglet. */
	const ownCalls = new Set<string>();
	/** Appels acceptés depuis cet onglet. */
	const acceptedCalls = new Set<string>();
	/** Appels terminés vus par cet onglet : on ignore les trames tardives. */
	const forget = (callId: string) => {
		ownCalls.delete(callId);
		acceptedCalls.delete(callId);
	};

	const sendOrWarn = (frame: ClientFrame) => {
		if (!send(frame)) console.warn(`[calls] ${frame.type} non envoyé : WebSocket fermé.`);
	};

	const signaling: CallSignaling = {
		invite(conversationId, targetUserId, callType) {
			return new Promise<string>((resolve, reject) => {
				if (pendingInvite) {
					reject(new Error('Un appel est déjà en cours de lancement.'));
					return;
				}
				const timer = setTimeout(() => {
					pendingInvite = null;
					reject(new Error("Le serveur n'a pas répondu à l'appel."));
				}, INVITE_TIMEOUT_MS);
				pendingInvite = {
					resolve: (callId) => {
						clearTimeout(timer);
						pendingInvite = null;
						resolve(callId);
					},
					reject: (error) => {
						clearTimeout(timer);
						pendingInvite = null;
						reject(error);
					},
				};
				const sent = send({
					type: 'call:invite',
					conversation_id: conversationId,
					target_user_id: targetUserId,
					call_type: callType === 'voice' ? 'audio' : 'video',
				});
				if (!sent) pendingInvite.reject(new Error('Connexion au serveur indisponible : réessayez dans un instant.'));
			});
		},
		accept(callId) {
			acceptedCalls.add(callId);
			sendOrWarn({ type: 'call:accept', call_id: callId });
		},
		reject(callId) {
			forget(callId);
			sendOrWarn({ type: 'call:reject', call_id: callId });
		},
		hangup(callId, reason = 'hangup') {
			forget(callId);
			sendOrWarn({ type: 'call:hangup', call_id: callId, reason });
		},
		signal(callId, _toUserId, payload) {
			// Le serveur déduit le destinataire de l'appel enregistré : pas de champ « to ».
			switch (payload.kind) {
				case 'offer':
				case 'answer':
					sendOrWarn({ type: `webrtc:${payload.kind}`, call_id: callId, sdp: payload.sdp });
					break;
				case 'ice':
					sendOrWarn({
						type: 'webrtc:ice-candidate',
						call_id: callId,
						candidate: payload.candidate.candidate ?? '',
						sdp_mid: payload.candidate.sdpMid ?? null,
						sdp_mline_index: payload.candidate.sdpMLineIndex ?? null,
					});
					break;
			}
		},
		subscribe(listener) {
			listeners.add(listener);
			return () => listeners.delete(listener);
		},
	};

	function handleFrame(frame: CallFrame) {
		switch (frame.type) {
			case 'webrtc:offer':
			case 'webrtc:answer':
				emit({
					type: 'signal',
					callId: frame.call_id,
					fromUserId: frame.from_user_id,
					payload: { kind: frame.type === 'webrtc:offer' ? 'offer' : 'answer', sdp: frame.sdp },
				});
				return;
			case 'webrtc:ice-candidate':
				// Candidat vide : fin de la collecte côté pair, rien à ajouter.
				if (!frame.candidate) return;
				emit({
					type: 'signal',
					callId: frame.call_id,
					fromUserId: frame.from_user_id,
					payload: {
						kind: 'ice',
						candidate: {
							candidate: frame.candidate,
							sdpMid: frame.sdp_mid,
							sdpMLineIndex: frame.sdp_mline_index,
						},
					},
				});
				return;
		}

		const { call } = frame;
		switch (frame.type) {
			case 'call:ringing':
				// Reçu par tous les onglets de l'appelant : seul celui qui a invité est concerné.
				if (pendingInvite) {
					ownCalls.add(call.id);
					pendingInvite.resolve(call.id);
				}
				break;
			case 'call:invite':
				if (!call.conversation_id || !call.caller_id) break; // conversation ou compte supprimé
				emit({
					type: 'incoming',
					callId: call.id,
					conversationId: call.conversation_id,
					callerId: call.caller_id,
					callType: call.call_type === 'video' ? 'video' : 'voice',
				});
				break;
			case 'call:accept':
				if (acceptedCalls.has(call.id) && call.caller_id) {
					// On a accepté depuis cet onglet : on envoie l'offre à l'appelant.
					emit({ type: 'joined', callId: call.id, participants: [call.caller_id] });
				} else if (ownCalls.has(call.id) && call.callee_id) {
					// Notre appel est accepté : l'appelé va nous envoyer son offre.
					emit({ type: 'participant-joined', callId: call.id, userId: call.callee_id });
				} else {
					emit({ type: 'ended', callId: call.id, reason: 'answered_elsewhere' });
				}
				break;
			case 'call:reject':
				if (ownCalls.has(call.id) && call.callee_id) {
					emit({ type: 'rejected', callId: call.id, userId: call.callee_id });
				} else {
					emit({ type: 'ended', callId: call.id, reason: 'answered_elsewhere' });
				}
				forget(call.id);
				break;
			case 'call:missed':
				emit({ type: 'ended', callId: call.id, reason: 'timeout' });
				forget(call.id);
				break;
			case 'call:hangup':
				emit({ type: 'ended', callId: call.id, reason: endReasonOf(call) });
				forget(call.id);
				break;
		}
	}

	function handleError(frame: { code: string; call_id?: string }): boolean {
		if (frame.call_id) {
			const callId = frame.call_id;
			console.warn(`[calls] commande refusée pour l'appel ${callId} : ${frame.code}`);
			// Appel que cet onglet suit encore (acceptation trop tardive, SDP trop gros…) : il ne
			// peut pas continuer. On le libère côté serveur (sans boucle : forget avant l'envoi)
			// et on prévient l'interface. Un appel déjà oublié (trame tardive) est ignoré.
			if (ownCalls.has(callId) || acceptedCalls.has(callId)) {
				signaling.hangup(callId, 'failed');
				emit({ type: 'ended', callId, reason: 'failed' });
			}
			return true;
		}
		if (pendingInvite && frame.code in INVITE_ERRORS) {
			pendingInvite.reject(new Error(INVITE_ERRORS[frame.code]));
			return true;
		}
		return false;
	}

	return { signaling, handleFrame, handleError };
}
