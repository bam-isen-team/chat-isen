/**
 * Connexion WebSocket temps réel (voir doc/backend/websocket-events.md).
 *
 * 1. POST /auth/ws-ticket (avec l'access token) → ticket à usage unique, 30 s.
 * 2. Ouverture de /ws, premier message : { type: 'auth', ticket }.
 * 3. Le serveur répond connection:ready puis conversations:subscribed.
 * Après une coupure, on redemande un ticket et on se reconnecte avec un délai
 * croissant ; l'appelant rattrape les messages manqués via REST.
 */
import { type Conversation, createWsTicket, type Message, UnauthorizedError, websocketUrl } from './client';

/**
 * Trames d'appel audio/vidéo : contrat PROPOSÉ au backend (issue #19), pas
 * encore livré. Voir src/calls/wsSignaling.ts.
 */
export type CallFrame =
	| { type: 'call:created'; call_id: string; conversation_id: string }
	| {
		type: 'call:incoming';
		call_id: string;
		conversation_id: string;
		caller_id: string;
		call_type: 'voice' | 'video';
	}
	| { type: 'call:joined'; call_id: string; participants: string[] }
	| { type: 'call:participant_joined'; call_id: string; user_id: string }
	| { type: 'call:participant_left'; call_id: string; user_id: string }
	| { type: 'call:rejected'; call_id: string; user_id: string }
	| { type: 'call:ended'; call_id: string; reason: string }
	| {
		type: 'call:signal';
		call_id: string;
		from_user_id: string;
		kind: 'offer' | 'answer' | 'ice';
		sdp?: string;
		candidate?: RTCIceCandidateInit;
	};

export type ServerFrame =
	| CallFrame
	| { type: 'connection:ready' }
	| { type: 'conversations:subscribed'; conversation_ids: string[] }
	| { type: 'conversation:subscribed'; conversation_id: string }
	| { type: 'message:new'; message: Message }
	| {
		type: 'message:read';
		conversation_id: string;
		message_id: string;
		user_id: string;
		read_at: string;
	}
	| {
		type: 'message:delivered';
		conversation_id: string;
		message_id: string;
		user_id: string;
		delivered_at: string;
	}
	// Présence : liste des utilisateurs en ligne à la connexion, puis changements.
	| { type: 'presence:snapshot'; online_user_ids: string[] }
	| { type: 'presence:update'; user_id: string; status: 'online' | 'offline' }
	// Groupes : même format que GET /conversations/{id} (participants compris).
	| { type: 'conversation:created'; conversation: Conversation }
	| { type: 'conversation:updated'; conversation: Conversation }
	// Retrait, départ ou suppression du groupe : la conversation disparaît.
	| { type: 'conversation:removed'; conversation_id: string }
	| { type: 'error'; code: string };

export type ClientFrame =
	| { type: 'message:send'; conversation_id: string; content: string }
	| { type: 'conversation:subscribe'; conversation_id: string }
	| { type: 'message:delivered'; conversation_id: string; message_id: string }
	| { type: 'message:read'; conversation_id: string; message_id: string }
	| { type: 'call:invite'; conversation_id: string; call_type: 'voice' | 'video' }
	| { type: 'call:accept'; call_id: string }
	| { type: 'call:reject'; call_id: string }
	| { type: 'call:hangup'; call_id: string }
	| {
		type: 'call:signal';
		call_id: string;
		to_user_id: string;
		kind: 'offer' | 'answer' | 'ice';
		sdp?: string;
		candidate?: RTCIceCandidateInit;
	};

export type SocketStatus = 'connecting' | 'open' | 'closed';

interface Handlers {
	onFrame: (frame: ServerFrame) => void;
	onStatus: (status: SocketStatus) => void;
	/** La session a expiré : il faut revenir à la page de connexion. */
	onUnauthorized: () => void;
}

/** Code de fermeture envoyé par le backend quand le ticket est refusé. */
const CLOSE_UNAUTHORIZED = 4401;
const MAX_RETRY_DELAY_MS = 30_000;

export class ChatSocket {
	private ws: WebSocket | null = null;
	/** Vrai après connection:ready (ticket accepté). */
	private ready = false;
	private stopped = false;
	private retries = 0;
	private retryTimer: ReturnType<typeof setTimeout> | null = null;

	constructor(private handlers: Handlers) {}

	start() {
		this.stopped = false;
		void this.connect();
	}

	stop() {
		this.stopped = true;
		if (this.retryTimer) clearTimeout(this.retryTimer);
		this.retryTimer = null;
		this.ws?.close(1000);
		this.ws = null;
	}

	get isOpen() {
		return this.ws?.readyState === WebSocket.OPEN && this.ready;
	}

	/** Envoie un message si la connexion est prête ; renvoie false sinon. */
	send(frame: ClientFrame): boolean {
		if (!this.isOpen || !this.ws) return false;
		this.ws.send(JSON.stringify(frame));
		return true;
	}

	private async connect() {
		if (this.stopped) return;
		this.ready = false;
		this.handlers.onStatus('connecting');

		let ticket: string;
		try {
			ticket = (await createWsTicket()).ticket;
		} catch (error) {
			if (error instanceof UnauthorizedError) {
				this.stopped = true;
				this.handlers.onUnauthorized();
				return;
			}
			this.scheduleReconnect();
			return;
		}
		if (this.stopped) return;

		const ws = new WebSocket(websocketUrl());
		this.ws = ws;

		ws.onopen = () => ws.send(JSON.stringify({ type: 'auth', ticket }));

		ws.onmessage = (event) => {
			let frame: ServerFrame;
			try {
				frame = JSON.parse(event.data as string);
			} catch {
				return;
			}
			if (frame.type === 'connection:ready') {
				this.ready = true;
				this.retries = 0;
				this.handlers.onStatus('open');
			}
			this.handlers.onFrame(frame);
		};

		ws.onclose = (event) => {
			if (this.ws !== ws) return; // ancienne connexion remplacée
			this.ws = null;
			this.ready = false;
			this.handlers.onStatus('closed');
			if (this.stopped) return;
			// 4401 : ticket refusé. Le prochain ticket passera par le refresh
			// de l'access token ; s'il échoue, onUnauthorized sera appelé.
			if (event.code === CLOSE_UNAUTHORIZED) this.retries = Math.max(this.retries, 1);
			this.scheduleReconnect();
		};
	}

	private scheduleReconnect() {
		if (this.stopped) return;
		this.handlers.onStatus('closed');
		const delay = Math.min(1000 * 2 ** this.retries, MAX_RETRY_DELAY_MS);
		this.retries += 1;
		this.retryTimer = setTimeout(() => {
			this.retryTimer = null;
			void this.connect();
		}, delay);
	}
}
