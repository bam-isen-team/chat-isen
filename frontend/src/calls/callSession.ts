/**
 * Connexions WebRTC d'un appel : une RTCPeerConnection par autre participant
 * (maillage). Un appel privé n'en a qu'une, un appel de groupe plusieurs.
 *
 * Qui envoie l'offre : celui qui rejoint l'appel envoie une offre à chacun des
 * participants déjà présents (« joined »). Les présents, eux, attendent l'offre :
 * pas de collision d'offres possible.
 *
 * Classe indépendante de Preact : elle ne connaît ni l'interface ni le transport
 * de la signalisation (on lui donne `sendSignal`).
 */
import { stopStream } from './media';
import type { PeerInfo, PeerState, SignalPayload } from './types';

/** Délai laissé à une connexion « disconnected » pour revenir avant de tenter un redémarrage ICE. */
const RECOVERY_DELAY_MS = 8000;

interface Peer {
	userId: string;
	pc: RTCPeerConnection;
	stream: MediaStream | null;
	state: PeerState;
	/** Vrai si c'est nous qui avons envoyé l'offre (seul ce côté relance l'ICE). */
	initiator: boolean;
	pendingIce: RTCIceCandidateInit[];
	restarted: boolean;
	recoveryTimer: ReturnType<typeof setTimeout> | null;
}

export interface CallSessionOptions {
	localStream: MediaStream;
	iceServers: RTCIceServer[];
	/** Appel vidéo : on veut recevoir la vidéo des autres même sans caméra locale. */
	receiveVideo: boolean;
	sendSignal: (toUserId: string, payload: SignalPayload) => void;
	/** Appelé à chaque changement visible (nouveau flux, changement d'état d'un participant). */
	onChange: () => void;
	/** Une connexion est définitivement perdue : l'appelant retire le participant. */
	onPeerFailed: (userId: string) => void;
}

export class CallSession {
	private peers = new Map<string, Peer>();
	private closed = false;

	constructor(private options: CallSessionOptions) {}

	get localStream() {
		return this.options.localStream;
	}

	getPeers(): PeerInfo[] {
		return [...this.peers.values()].map(({ userId, stream, state }) => ({ userId, stream, state }));
	}

	has(userId: string) {
		return this.peers.has(userId);
	}

	/** Prépare la connexion vers un participant ; `initiator` : on envoie l'offre. */
	async connect(userId: string, initiator: boolean) {
		if (this.closed || this.peers.has(userId)) return;
		const peer = this.createPeer(userId, initiator);
		if (initiator) await this.sendOffer(peer, false);
	}

	async handleSignal(fromUserId: string, payload: SignalPayload) {
		if (this.closed) return;
		try {
			if (payload.kind === 'offer') {
				const peer = this.peers.get(fromUserId) ?? this.createPeer(fromUserId, false);
				await peer.pc.setRemoteDescription({ type: 'offer', sdp: payload.sdp });
				await this.flushIce(peer);
				const answer = await peer.pc.createAnswer();
				await peer.pc.setLocalDescription(answer);
				this.options.sendSignal(fromUserId, { kind: 'answer', sdp: answer.sdp ?? '' });
				return;
			}
			const peer = this.peers.get(fromUserId);
			if (!peer) return;
			if (payload.kind === 'answer') {
				await peer.pc.setRemoteDescription({ type: 'answer', sdp: payload.sdp });
				await this.flushIce(peer);
			} else if (peer.pc.remoteDescription) {
				await peer.pc.addIceCandidate(payload.candidate);
			} else {
				peer.pendingIce.push(payload.candidate);
			}
		} catch {
			this.fail(fromUserId);
		}
	}

	removePeer(userId: string) {
		const peer = this.peers.get(userId);
		if (!peer) return;
		this.disposePeer(peer);
		this.peers.delete(userId);
		this.options.onChange();
	}

	/** Micro : on désactive la piste (instantané, pas de nouvelle demande d'autorisation). */
	setMicEnabled(enabled: boolean) {
		this.options.localStream.getAudioTracks().forEach((track) => (track.enabled = enabled));
	}

	setCameraEnabled(enabled: boolean) {
		this.options.localStream.getVideoTracks().forEach((track) => (track.enabled = enabled));
	}

	/** Ferme toutes les connexions et arrête micro et caméra. */
	close() {
		this.closed = true;
		this.peers.forEach((peer) => this.disposePeer(peer));
		this.peers.clear();
		stopStream(this.options.localStream);
	}

	// --- interne -------------------------------------------------------------

	private createPeer(userId: string, initiator: boolean): Peer {
		const pc = new RTCPeerConnection({ iceServers: this.options.iceServers });
		const peer: Peer = {
			userId,
			pc,
			stream: null,
			state: 'connecting',
			initiator,
			pendingIce: [],
			restarted: false,
			recoveryTimer: null,
		};
		this.peers.set(userId, peer);

		this.options.localStream.getTracks().forEach((track) => pc.addTrack(track, this.options.localStream));
		// Sans piste vidéo locale, l'offre n'aurait pas de section vidéo : les autres ne pourraient pas nous envoyer la leur.
		if (this.options.receiveVideo && this.options.localStream.getVideoTracks().length === 0) {
			pc.addTransceiver('video', { direction: 'recvonly' });
		}

		pc.onicecandidate = (event) => {
			if (event.candidate) {
				this.options.sendSignal(userId, { kind: 'ice', candidate: event.candidate.toJSON() });
			}
		};
		pc.ontrack = (event) => {
			peer.stream = event.streams[0] ?? new MediaStream([event.track]);
			this.options.onChange();
		};
		pc.onconnectionstatechange = () => this.onConnectionState(peer);
		return peer;
	}

	private onConnectionState(peer: Peer) {
		if (this.closed || this.peers.get(peer.userId) !== peer) return;
		switch (peer.pc.connectionState) {
			case 'connected':
				this.clearRecovery(peer);
				peer.restarted = false;
				this.setState(peer, 'connected');
				break;
			case 'disconnected':
				this.setState(peer, 'reconnecting');
				this.clearRecovery(peer);
				peer.recoveryTimer = setTimeout(() => void this.recover(peer), RECOVERY_DELAY_MS);
				break;
			case 'failed':
				void this.recover(peer);
				break;
		}
	}

	/** Une seule tentative de redémarrage ICE (côté initiateur), sinon la connexion est abandonnée. */
	private async recover(peer: Peer) {
		this.clearRecovery(peer);
		if (this.closed || peer.pc.connectionState === 'connected') return;
		if (peer.initiator && !peer.restarted) {
			peer.restarted = true;
			this.setState(peer, 'reconnecting');
			try {
				await this.sendOffer(peer, true);
				// Si l'ICE ne repart pas non plus, on abandonne.
				peer.recoveryTimer = setTimeout(() => {
					if (peer.pc.connectionState !== 'connected') this.fail(peer.userId);
				}, RECOVERY_DELAY_MS);
				return;
			} catch {
				// on tombe dans l'abandon ci-dessous
			}
		}
		this.fail(peer.userId);
	}

	private async sendOffer(peer: Peer, iceRestart: boolean) {
		try {
			const offer = await peer.pc.createOffer({ iceRestart });
			await peer.pc.setLocalDescription(offer);
			this.options.sendSignal(peer.userId, { kind: 'offer', sdp: offer.sdp ?? '' });
		} catch (error) {
			if (!iceRestart) this.fail(peer.userId);
			else throw error;
		}
	}

	private async flushIce(peer: Peer) {
		const queued = peer.pendingIce.splice(0);
		for (const candidate of queued) await peer.pc.addIceCandidate(candidate);
	}

	private setState(peer: Peer, state: PeerState) {
		if (peer.state === state) return;
		peer.state = state;
		this.options.onChange();
	}

	private fail(userId: string) {
		const peer = this.peers.get(userId);
		if (!peer || this.closed) return;
		this.setState(peer, 'failed');
		this.options.onPeerFailed(userId);
	}

	private clearRecovery(peer: Peer) {
		if (peer.recoveryTimer) clearTimeout(peer.recoveryTimer);
		peer.recoveryTimer = null;
	}

	private disposePeer(peer: Peer) {
		this.clearRecovery(peer);
		peer.pc.onicecandidate = null;
		peer.pc.ontrack = null;
		peer.pc.onconnectionstatechange = null;
		peer.pc.close();
	}
}
