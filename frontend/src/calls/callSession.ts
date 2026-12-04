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
import type { CallQualityStats, PeerInfo, PeerState, SignalPayload } from './types';

/** Délai laissé à une connexion « disconnected » pour revenir avant de tenter un redémarrage ICE. */
const RECOVERY_DELAY_MS = 8000;
const STATS_INTERVAL_MS = 1500;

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
	previousBytes: Map<string, { bytes: number; timestamp: number }>;
	previousPackets: Map<string, { lost: number; received: number }>;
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
	/** Publishes aggregated WebRTC quality metrics while the call is active. */
	onStats: (stats: CallQualityStats) => void;
}

export class CallSession {
	private peers = new Map<string, Peer>();
	private closed = false;
	private statsTimer: ReturnType<typeof setTimeout> | null = null;
	private statsStarted = false;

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

	/** Begin polling live connection and media statistics without overlapping requests. */
	startStats() {
		if (this.closed || this.statsStarted) return;
		this.statsStarted = true;
		void this.collectStats();
	}

	/** Ferme toutes les connexions et arrête micro et caméra. */
	close() {
		this.closed = true;
		if (this.statsTimer) clearTimeout(this.statsTimer);
		this.statsTimer = null;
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
			previousBytes: new Map(),
				previousPackets: new Map(),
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

	/** Samples all peers and reports one compact set of call-wide metrics. */
	private async collectStats() {
		if (this.closed) return;
		const peers = [...this.peers.values()].filter((peer) => peer.pc.connectionState !== 'closed');
		if (peers.length === 0) return;

		const values: CallQualityStats[] = [];
		await Promise.all(
			peers.map(async (peer) => {
				try {
					const report = await peer.pc.getStats();
					if (!this.closed) values.push(this.readPeerStats(peer, report));
				} catch {
					// A browser may reject a sample while a peer connection is being replaced.
				}
			}),
		);
		if (this.closed) return;
		if (values.length > 0) this.options.onStats(aggregateStats(values));
		this.statsTimer = setTimeout(() => {
			this.statsTimer = null;
			void this.collectStats();
		}, STATS_INTERVAL_MS);
	}

	/** Reads optional RTCStatsReport fields defensively for browser compatibility. */
	private readPeerStats(peer: Peer, report: RTCStatsReport): CallQualityStats {
		let rttMs: number | null = null;
		let inboundLost = 0;
		let inboundReceived = 0;
		let jitterTotal = 0;
		let jitterCount = 0;
		let inboundBitrateKbps: number | null = null;
		let outboundBitrateKbps: number | null = null;
		let videoResolution: string | null = null;
		let videoFps: number | null = null;
		let connectionType: CallQualityStats['connectionType'] = 'unknown';

		for (const stat of report.values()) {
			const item = stat as RTCStats & Record<string, unknown>;
			if (item.type === 'candidate-pair' && (item.selected === true || item.nominated === true)) {
				const seconds = finiteNumber(item.currentRoundTripTime);
				if (seconds !== null) rttMs = seconds * 1000;
				const local = report.get(String(item.localCandidateId)) as (RTCStats & Record<string, unknown>) | undefined;
				const candidateType = local?.candidateType;
				if (candidateType === 'host' || candidateType === 'srflx' || candidateType === 'relay') connectionType = candidateType;
			}
			if (item.type === 'transport' && typeof item.selectedCandidatePairId === 'string') {
				const pair = report.get(item.selectedCandidatePairId) as (RTCStats & Record<string, unknown>) | undefined;
				const seconds = finiteNumber(pair?.currentRoundTripTime);
				if (seconds !== null) rttMs = seconds * 1000;
				const local = report.get(String(pair?.localCandidateId)) as (RTCStats & Record<string, unknown>) | undefined;
				const candidateType = local?.candidateType;
				if (candidateType === 'host' || candidateType === 'srflx' || candidateType === 'relay') connectionType = candidateType;
			}
			if (item.type === 'inbound-rtp' && item.isRemote !== true) {
				const packets = this.packetLoss(peer, item);
				inboundLost += packets.lost;
				inboundReceived += packets.received;
				const jitter = finiteNumber(item.jitter);
				if (jitter !== null) {
					jitterTotal += jitter * 1000;
					jitterCount += 1;
				}
				if (item.kind === 'video' || item.mediaType === 'video') {
					const width = finiteNumber(item.frameWidth);
					const height = finiteNumber(item.frameHeight);
					if (width !== null && height !== null) videoResolution = `${width} × ${height}`;
					videoFps = finiteNumber(item.framesPerSecond);
				}
				inboundBitrateKbps = addRates(inboundBitrateKbps, this.bitrate(peer, item, 'inbound'));
			}
			if (item.type === 'remote-inbound-rtp') {
				const packets = this.packetLoss(peer, item);
				inboundLost += packets.lost;
				inboundReceived += packets.received;
				const seconds = finiteNumber(item.roundTripTime);
				if (seconds !== null) rttMs = seconds * 1000;
			}
			if (item.type === 'outbound-rtp' && item.isRemote !== true) {
				outboundBitrateKbps = addRates(outboundBitrateKbps, this.bitrate(peer, item, 'outbound'));
			}
		}

		const totalPackets = inboundLost + inboundReceived;
		return {
			rttMs,
			packetLossPercent: totalPackets > 0 ? (inboundLost / totalPackets) * 100 : null,
			jitterMs: jitterCount > 0 ? jitterTotal / jitterCount : null,
			inboundBitrateKbps,
			outboundBitrateKbps,
			videoResolution,
			videoFps,
			connectionType,
		};
	}

	/** Computes bitrate from consecutive byte counters and timestamps. */
	private bitrate(peer: Peer, item: RTCStats & Record<string, unknown>, direction: string): number | null {
		const bytes = finiteNumber(item.bytesReceived) ?? finiteNumber(item.bytesSent);
		const timestamp = finiteNumber(item.timestamp);
		if (bytes === null || timestamp === null) return null;
		const key = `${direction}:${String(item.id)}`;
		const previous = peer.previousBytes.get(key);
		peer.previousBytes.set(key, { bytes, timestamp });
		if (!previous || timestamp <= previous.timestamp || bytes < previous.bytes) return null;
		return ((bytes - previous.bytes) * 8) / (timestamp - previous.timestamp);
	}

	/** Calculates packet loss for this interval instead of over the full call. */
	private packetLoss(peer: Peer, item: RTCStats & Record<string, unknown>) {
		const lost = Math.max(0, finiteNumber(item.packetsLost) ?? 0);
		const received = Math.max(0, finiteNumber(item.packetsReceived) ?? 0);
		const key = String(item.id);
		const previous = peer.previousPackets.get(key);
		peer.previousPackets.set(key, { lost, received });
		if (!previous) return { lost, received };
		return {
			lost: lost >= previous.lost ? lost - previous.lost : lost,
			received: received >= previous.received ? received - previous.received : received,
		};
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

function finiteNumber(value: unknown): number | null {
	return typeof value === 'number' && Number.isFinite(value) ? value : null;
}

function addRates(current: number | null, next: number | null): number | null {
	if (current === null) return next;
	return next === null ? current : current + next;
}

/** Combines peer measurements by averaging latency and summing media bitrates. */
function aggregateStats(values: CallQualityStats[]): CallQualityStats {
	const average = (items: Array<number | null>) => {
		const available = items.filter((value): value is number => value !== null);
		return available.length ? available.reduce((sum, value) => sum + value, 0) / available.length : null;
	};
	const sum = (items: Array<number | null>) => items.some((value) => value !== null)
		? items.reduce<number>((total, value) => total + (value ?? 0), 0)
		: null;
	const connectionType = values.find((value) => value.connectionType === 'relay')?.connectionType
		?? values.find((value) => value.connectionType !== 'unknown')?.connectionType
		?? 'unknown';
	return {
		rttMs: average(values.map((value) => value.rttMs)),
		packetLossPercent: average(values.map((value) => value.packetLossPercent)),
		jitterMs: average(values.map((value) => value.jitterMs)),
		inboundBitrateKbps: sum(values.map((value) => value.inboundBitrateKbps)),
		outboundBitrateKbps: sum(values.map((value) => value.outboundBitrateKbps)),
		videoResolution: values.find((value) => value.videoResolution)?.videoResolution ?? null,
		videoFps: average(values.map((value) => value.videoFps)),
		connectionType,
	};
}
