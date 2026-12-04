/**
 * Faux serveur de signalisation pour le développement : les onglets d'un même
 * navigateur s'échangent les messages par BroadcastChannel. Il imite le
 * comportement attendu du backend (invitation, acceptation, refus, raccrochage,
 * relais offer / answer / ICE) pour tester toute l'interface sans backend d'appels.
 *
 * Pour essayer : ouvrir le chat dans deux onglets (comptes différents ou non),
 * lancer un appel dans l'un, répondre dans l'autre. Chaque onglet a un
 * identifiant de participant factice (« fake-… »), car un même compte peut
 * être connecté dans les deux onglets.
 */
import type { CallSignaling, CallType, EndReason, SignalingEvent, SignalPayload } from './types';

type Message =
	| { op: 'invite'; from: string; callId: string; conversationId: string; callType: CallType }
	| { op: 'accept'; from: string; callId: string }
	| { op: 'reject'; from: string; callId: string }
	| { op: 'hangup'; from: string; callId: string }
	| { op: 'signal'; from: string; to: string; callId: string; payload: SignalPayload };

interface CallRecord {
	callerId: string;
	status: 'ringing' | 'ongoing' | 'ended';
	/** Participants actuellement dans l'appel. */
	participants: Set<string>;
}

export const FAKE_PEER_PREFIX = 'fake-';

export function createFakeSignaling(): CallSignaling {
	const selfId = `${FAKE_PEER_PREFIX}${Math.random().toString(36).slice(2, 8)}`;
	const channel = new BroadcastChannel('chatisen-fake-calls');
	const listeners = new Set<(event: SignalingEvent) => void>();
	const calls = new Map<string, CallRecord>();

	const emit = (event: SignalingEvent) => listeners.forEach((listener) => listener(event));
	const post = (message: Message) => channel.postMessage(message);

	function end(callId: string, reason: EndReason) {
		const record = calls.get(callId);
		if (!record || record.status === 'ended') return;
		record.status = 'ended';
		emit({ type: 'ended', callId, reason });
	}

	channel.onmessage = (event: MessageEvent<Message>) => {
		const message = event.data;
		if (message.from === selfId) return;
		const record = calls.get(message.callId);

		switch (message.op) {
			case 'invite':
				calls.set(message.callId, {
					callerId: message.from,
					status: 'ringing',
					participants: new Set([message.from]),
				});
				emit({
					type: 'incoming',
					callId: message.callId,
					conversationId: message.conversationId,
					callerId: message.from,
					callType: message.callType,
				});
				break;
			case 'accept':
				if (!record || record.status === 'ended') break;
				// Seuls ceux qui sont déjà dans l'appel voient arriver le nouveau participant.
				if (record.participants.has(selfId)) {
					emit({ type: 'participant-joined', callId: message.callId, userId: message.from });
				}
				record.participants.add(message.from);
				record.status = 'ongoing';
				break;
			case 'reject':
				if (record?.participants.has(selfId)) {
					emit({ type: 'rejected', callId: message.callId, userId: message.from });
				}
				break;
			case 'hangup':
				if (!record || record.status === 'ended') break;
				if (record.status === 'ringing' && message.from === record.callerId) {
					// L'appelant raccroche avant que quiconque réponde.
					end(message.callId, 'hangup');
					break;
				}
				record.participants.delete(message.from);
				if (record.participants.has(selfId)) {
					emit({ type: 'participant-left', callId: message.callId, userId: message.from });
					if (record.participants.size <= 1) end(message.callId, 'hangup');
				}
				break;
			case 'signal':
				if (message.to === selfId) {
					emit({
						type: 'signal',
						callId: message.callId,
						fromUserId: message.from,
						payload: message.payload,
					});
				}
				break;
		}
	};

	return {
		async invite(conversationId, _targetUserId, callType) {
			const callId = crypto.randomUUID();
			calls.set(callId, { callerId: selfId, status: 'ringing', participants: new Set([selfId]) });
			post({ op: 'invite', from: selfId, callId, conversationId, callType });
			return callId;
		},
		accept(callId) {
			const record = calls.get(callId);
			if (!record || record.status === 'ended') return;
			const existing = [...record.participants].filter((id) => id !== selfId);
			record.participants.add(selfId);
			record.status = 'ongoing';
			post({ op: 'accept', from: selfId, callId });
			emit({ type: 'joined', callId, participants: existing });
		},
		reject(callId) {
			post({ op: 'reject', from: selfId, callId });
			calls.delete(callId);
		},
		hangup(callId) {
			post({ op: 'hangup', from: selfId, callId });
			calls.delete(callId);
		},
		signal(callId, toUserId, payload) {
			post({ op: 'signal', from: selfId, to: toUserId, callId, payload });
		},
		subscribe(listener) {
			listeners.add(listener);
			return () => listeners.delete(listener);
		},
	};
}
