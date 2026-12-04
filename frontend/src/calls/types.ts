/**
 * Types communs de la fonctionnalité d'appels audio/vidéo.
 *
 * Le reste du code d'appel ne connaît que l'interface CallSignaling : la façon
 * dont les messages de signalisation voyagent (faux serveur local, WebSocket du
 * backend) est un détail des fichiers fakeSignaling.ts et wsSignaling.ts.
 *
 * Les appels sont en 1-à-1 (conversation privée à deux membres), comme le
 * backend les autorise. CallSession sait gérer plusieurs pairs, mais l'interface
 * ne propose pas d'appel de groupe.
 */

export type CallType = 'voice' | 'video';

/** Pourquoi un appel s'est terminé. */
export type EndReason =
	| 'hangup'
	| 'rejected'
	| 'timeout'
	| 'busy'
	| 'disconnected'
	| 'failed'
	/** Un autre onglet du même compte a répondu ou refusé. */
	| 'answered_elsewhere';

/** Raison envoyée avec un raccrochage : `failed` si la connexion média n'a pas pu s'établir. */
export type HangupReason = 'hangup' | 'failed';

/** Contenu d'un message de signalisation WebRTC échangé entre deux participants. */
export type SignalPayload =
	| { kind: 'offer'; sdp: string }
	| { kind: 'answer'; sdp: string }
	| { kind: 'ice'; candidate: RTCIceCandidateInit };

export interface IncomingCallInfo {
	callId: string;
	conversationId: string;
	callerId: string;
	callType: CallType;
}

/** Événements que la signalisation remet à l'état d'appel. */
export type SignalingEvent =
	| ({ type: 'incoming' } & IncomingCallInfo)
	/** Vous avez rejoint l'appel : voici les participants déjà présents (à qui envoyer une offre). */
	| { type: 'joined'; callId: string; participants: string[] }
	| { type: 'participant-joined'; callId: string; userId: string }
	| { type: 'participant-left'; callId: string; userId: string }
	| { type: 'rejected'; callId: string; userId: string }
	| { type: 'ended'; callId: string; reason: EndReason }
	| { type: 'signal'; callId: string; fromUserId: string; payload: SignalPayload };

export interface CallSignaling {
	/**
	 * Fait sonner l'autre membre d'une conversation privée ; renvoie l'identifiant
	 * de l'appel une fois l'invitation acceptée par le serveur (« ringing »).
	 */
	invite(conversationId: string, targetUserId: string, callType: CallType): Promise<string>;
	accept(callId: string): void;
	reject(callId: string): void;
	hangup(callId: string, reason?: HangupReason): void;
	/** Envoie un message offer / answer / ICE à un participant. */
	signal(callId: string, toUserId: string, payload: SignalPayload): void;
	subscribe(listener: (event: SignalingEvent) => void): () => void;
}

export type PeerState = 'connecting' | 'connected' | 'reconnecting' | 'failed';

export interface PeerInfo {
	userId: string;
	stream: MediaStream | null;
	state: PeerState;
}

/** Statut affiché dans la vue d'appel. */
export type CallStatus = 'connecting' | 'connected' | 'reconnecting';

/** Aggregated media and network measurements for the active call. */
export interface CallQualityStats {
	rttMs: number | null;
	packetLossPercent: number | null;
	jitterMs: number | null;
	inboundBitrateKbps: number | null;
	outboundBitrateKbps: number | null;
	videoResolution: string | null;
	videoFps: number | null;
	connectionType: 'host' | 'srflx' | 'relay' | 'unknown';
}
