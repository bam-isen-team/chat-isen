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
import type { ParticipantReceiptMarkers } from './receiptStatus';

/**
 * Trames d'appel audio/vidéo 1-à-1 du backend (doc/backend/websocket-events.md,
 * section « Audio/video calls »). Traduites en événements par src/calls/wsSignaling.ts.
 */
export type BackendCallType = 'audio' | 'video';
export type BackendCallStatus = 'ringing' | 'active' | 'declined' | 'missed' | 'ended';
export type BackendEndReason = 'hangup' | 'declined' | 'timeout' | 'disconnected' | 'failed';

/** Métadonnées d'un appel, telles que renvoyées par le backend (jamais de SDP ni d'ICE). */
export interface CallRecord {
	id: string;
	conversation_id: string | null;
	caller_id: string | null;
	callee_id: string | null;
	call_type: BackendCallType;
	status: BackendCallStatus;
	started_at: string;
	answered_at: string | null;
	ended_at: string | null;
	end_reason: BackendEndReason | null;
}

export type CallLifecycleFrame = {
	type: 'call:ringing' | 'call:invite' | 'call:accept' | 'call:reject' | 'call:missed' | 'call:hangup';
	call: CallRecord;
};

export type WebRtcFrame =
	| { type: 'webrtc:offer' | 'webrtc:answer'; call_id: string; from_user_id: string; sdp: string }
	| {
		type: 'webrtc:ice-candidate';
		call_id: string;
		from_user_id: string;
		candidate: string;
		sdp_mid: string | null;
		sdp_mline_index: number | null;
	};

export type CallFrame = CallLifecycleFrame | WebRtcFrame;

export type ServerFrame =
	| CallFrame
	| { type: 'connection:ready' }
	| {
		type: 'conversations:subscribed';
		conversation_ids: string[];
		receipt_markers?: ParticipantReceiptMarkers[];
	}
	| { type: 'conversation:subscribed'; conversation_id: string }
	| { type: 'message:new'; message: Message }
	| { type: 'message:sent'; message: Message }
	| {
		type: 'message:read';
		conversation_id: string;
		message_id: string;
		message_created_at: string;
		user_id: string;
		read_at: string;
	}
	| {
		type: 'message:delivered';
		conversation_id: string;
		message_id: string;
		message_created_at: string;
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
	// call_id : présent quand l'erreur concerne une commande d'appel sur un appel existant.
	| { type: 'error'; code: string; call_id?: string };

export type ClientFrame =
	| { type: 'message:send'; conversation_id: string; content: string; client_message_id?: string }
	| { type: 'conversation:subscribe'; conversation_id: string }
	| { type: 'message:delivered'; conversation_id: string; message_id: string }
	| { type: 'message:read'; conversation_id: string; message_id: string }
	| { type: 'call:invite'; conversation_id: string; target_user_id: string; call_type: BackendCallType }
	| { type: 'call:accept'; call_id: string }
	| { type: 'call:reject'; call_id: string }
	| { type: 'call:hangup'; call_id: string; reason?: 'hangup' | 'failed' }
	| { type: 'webrtc:offer' | 'webrtc:answer'; call_id: string; sdp: string }
	| {
		type: 'webrtc:ice-candidate';
		call_id: string;
		candidate: string;
		sdp_mid?: string | null;
		sdp_mline_index?: number | null;
	};

export type SocketStatus = 'connecting' | 'reconnecting' | 'open' | 'closed';

interface Handlers {
	onFrame: (frame: ServerFrame) => void;
	onStatus: (status: SocketStatus) => void;
	/** La session a expiré : il faut revenir à la page de connexion. */
	onUnauthorized: () => void;
}

/** Code de fermeture envoyé par le backend quand le ticket est refusé. */
const CLOSE_UNAUTHORIZED = 4401;
const MAX_RETRY_DELAY_MS = 30_000;
const OUTBOUND_QUEUE_KEY = 'chatisen.ws.outbound';

function randomId(): string {
	if (typeof crypto !== 'undefined' && 'randomUUID' in crypto) return crypto.randomUUID();
	return `${Date.now()}-${Math.random().toString(36).slice(2)}`;
}

export class ChatSocket {
	private ws: WebSocket | null = null;
	/** Vrai après connection:ready (ticket accepté). */
	private ready = false;
	private stopped = false;
	private retries = 0;
	private retryTimer: ReturnType<typeof setTimeout> | null = null;
	private outboundQueue: ClientFrame[] = [];
	private sentOnConnection = new Set<string>();
	private readonly outboundQueueKey: string;

	constructor(private handlers: Handlers, userId?: string) {
		this.outboundQueueKey = userId
			? `${OUTBOUND_QUEUE_KEY}.${userId}`
			: OUTBOUND_QUEUE_KEY;
		try {
			const saved = typeof localStorage === 'undefined'
				? null
				: JSON.parse(localStorage.getItem(this.outboundQueueKey) ?? '[]');
			if (Array.isArray(saved)) this.outboundQueue = saved as ClientFrame[];
		} catch {
			this.outboundQueue = [];
		}
	}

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
		this.ready = false;
		this.sentOnConnection.clear();
		this.handlers.onStatus('closed');
	}

	get isOpen() {
		return this.ws?.readyState === WebSocket.OPEN && this.ready;
	}

	/** Envoie immédiatement ou conserve les frames hors ligne pertinentes pour un envoi ultérieur. */
	send(frame: ClientFrame): boolean {
		if (frame.type === 'message:send' && !frame.client_message_id) {
			frame = { ...frame, client_message_id: randomId() };
		}
		if (frame.type === 'message:send') {
			this.enqueue(frame);
			this.flushQueue();
			return true;
		}
		if (this.isOpen && this.ws) {
			this.ws.send(JSON.stringify(frame));
			return true;
		}
		return false;
	}

	/** Retire un envoi de la file après qu'il a été confirmé par le serveur ou REST. */
	confirmSent(conversationId: string, clientMessageId: string) {
		const key = `message:send:${conversationId}:${clientMessageId}`;
		const next = this.outboundQueue.filter((frame) =>
			!(frame.type === 'message:send'
				&& frame.conversation_id === conversationId
				&& frame.client_message_id === clientMessageId),
		);
		if (next.length !== this.outboundQueue.length) {
			this.outboundQueue = next;
			this.sentOnConnection.delete(key);
			this.persistQueue();
		}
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
				this.flushQueue();
			}
			if (frame.type === 'message:new' || frame.type === 'message:sent') {
				if (frame.message.client_message_id) {
					this.confirmSent(frame.message.conversation_id, frame.message.client_message_id);
				}
			}
			this.handlers.onFrame(frame);
		};

		ws.onclose = (event) => {
			if (this.ws !== ws) return; // ancienne connexion remplacée
			this.ws = null;
			this.ready = false;
			this.sentOnConnection.clear();
			if (this.stopped) return;
			// 4401 : ticket refusé. Le prochain ticket passera par le refresh
			// de l'access token ; s'il échoue, onUnauthorized sera appelé.
			if (event.code === CLOSE_UNAUTHORIZED) this.retries = Math.max(this.retries, 1);
			this.scheduleReconnect();
		};
	}

	private scheduleReconnect() {
		if (this.stopped) return;
		this.handlers.onStatus('reconnecting');
		const exponential = Math.min(1000 * 2 ** this.retries, MAX_RETRY_DELAY_MS);
		const jitter = Math.floor(Math.random() * 250);
		const delay = Math.min(exponential + jitter, MAX_RETRY_DELAY_MS);
		this.retries += 1;
		this.retryTimer = setTimeout(() => {
			this.retryTimer = null;
			void this.connect();
		}, delay);
	}

	private enqueue(frame: ClientFrame) {
		const alreadyQueued = this.outboundQueue.some((candidate) => {
			if (candidate.type !== frame.type) return false;
			if (candidate.type === 'message:send' && frame.type === 'message:send') {
				return candidate.client_message_id === frame.client_message_id;
			}
			if ('conversation_id' in candidate && 'conversation_id' in frame) {
				return candidate.conversation_id === frame.conversation_id
					&& 'message_id' in candidate
					&& 'message_id' in frame
					&& candidate.message_id === frame.message_id;
			}
			return false;
		});
		if (alreadyQueued) return;
		this.outboundQueue.push(frame);
		this.persistQueue();
	}

	private persistQueue() {
		if (typeof localStorage === 'undefined') return;
		localStorage.setItem(this.outboundQueueKey, JSON.stringify(this.outboundQueue));
	}

	private flushQueue() {
		if (!this.isOpen || !this.ws) return;
		const remaining: ClientFrame[] = [];
		for (const frame of this.outboundQueue) {
			const key = this.frameKey(frame);
			if (this.sentOnConnection.has(key)) {
				remaining.push(frame);
				continue;
			}
			try {
				this.ws.send(JSON.stringify(frame));
				this.sentOnConnection.add(key);
				remaining.push(frame);
			} catch {
				remaining.push(frame);
			}
		}
		this.outboundQueue = remaining;
		this.persistQueue();
	}

	private frameKey(frame: ClientFrame): string {
		if (frame.type === 'message:send') {
			return `message:send:${frame.conversation_id}:${frame.client_message_id}`;
		}
		return `${frame.type}:${'conversation_id' in frame ? frame.conversation_id : ''}`;
	}
}
