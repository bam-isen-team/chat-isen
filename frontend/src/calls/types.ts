/**
 * Types communs de la fonctionnalité d'appels audio/vidéo.
 *
 * Le reste du code d'appel ne connaît que l'interface CallSignaling : la façon
 * dont les messages de signalisation voyagent (faux serveur local, WebSocket du
 * backend) est un détail des fichiers fakeSignaling.ts et wsSignaling.ts.
 */

export type CallType = 'voice' | 'video';

/** Pourquoi un appel s'est terminé (même vocabulaire que le contrat de signalisation). */
export type EndReason =
	| 'hangup'
	| 'rejected'
	| 'timeout'
	| 'busy'
	| 'disconnected'
	| 'failed';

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
	/** Lance un appel dans une conversation ; renvoie l'identifiant de l'appel. */
	invite(conversationId: string, callType: CallType): Promise<string>;
	accept(callId: string): void;
	reject(callId: string): void;
	hangup(callId: string): void;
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
