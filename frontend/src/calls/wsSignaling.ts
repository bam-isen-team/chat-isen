/**
 * Signalisation d'appel par le WebSocket du backend.
 *
 * ATTENTION : les formats de trames ci-dessous sont le contrat PROPOSÉ au
 * backend (issue #19), pas un contrat livré : à confirmer ou à corriger avec
 * lui. Si les trames réelles diffèrent, seul ce fichier (et les types de trames
 * dans api/socket.ts) est à adapter.
 *
 *   client → serveur
 *     call:invite  { conversation_id, call_type: 'voice' | 'video' }
 *     call:accept  { call_id }      call:reject { call_id }      call:hangup { call_id }
 *     call:signal  { call_id, to_user_id, kind: 'offer'|'answer'|'ice', sdp? , candidate? }
 *   serveur → client
 *     call:created      { call_id, conversation_id }             (réponse à call:invite)
 *     call:incoming     { call_id, conversation_id, caller_id, call_type }
 *     call:joined       { call_id, participants: user_id[] }     (à celui qui accepte)
 *     call:participant_joined / call:participant_left { call_id, user_id }
 *     call:rejected     { call_id, user_id }
 *     call:ended        { call_id, reason }
 *     call:signal       { call_id, from_user_id, kind, sdp?, candidate? }
 */
import type { CallFrame, ClientFrame, ServerFrame } from '../api/socket';
import type { CallSignaling, EndReason, SignalingEvent, SignalPayload } from './types';

export function isCallFrame(frame: ServerFrame): frame is CallFrame {
	return frame.type.startsWith('call:');
}

const INVITE_TIMEOUT_MS = 10_000;

const END_REASONS: EndReason[] = ['hangup', 'rejected', 'timeout', 'busy', 'disconnected', 'failed'];

function toPayload(frame: Extract<CallFrame, { type: 'call:signal' }>): SignalPayload | null {
	if (frame.kind === 'ice' && frame.candidate) return { kind: 'ice', candidate: frame.candidate };
	if ((frame.kind === 'offer' || frame.kind === 'answer') && frame.sdp) {
		return { kind: frame.kind, sdp: frame.sdp };
	}
	return null;
}

export function createWsSignaling(send: (frame: ClientFrame) => boolean): {
	signaling: CallSignaling;
	handleFrame: (frame: CallFrame) => void;
} {
	const listeners = new Set<(event: SignalingEvent) => void>();
	const emit = (event: SignalingEvent) => listeners.forEach((listener) => listener(event));
	let pendingInvite: ((callId: string) => void) | null = null;

	const signaling: CallSignaling = {
		invite(conversationId, callType) {
			return new Promise<string>((resolve, reject) => {
				const timer = setTimeout(() => {
					pendingInvite = null;
					reject(new Error("Le serveur n'a pas répondu à l'appel."));
				}, INVITE_TIMEOUT_MS);
				pendingInvite = (callId) => {
					clearTimeout(timer);
					resolve(callId);
				};
				if (!send({ type: 'call:invite', conversation_id: conversationId, call_type: callType })) {
					clearTimeout(timer);
					pendingInvite = null;
					reject(new Error('Connexion au serveur indisponible : réessayez dans un instant.'));
				}
			});
		},
		accept: (callId) => void send({ type: 'call:accept', call_id: callId }),
		reject: (callId) => void send({ type: 'call:reject', call_id: callId }),
		hangup: (callId) => void send({ type: 'call:hangup', call_id: callId }),
		signal(callId, toUserId, payload) {
			send({
				type: 'call:signal',
				call_id: callId,
				to_user_id: toUserId,
				kind: payload.kind,
				...(payload.kind === 'ice' ? { candidate: payload.candidate } : { sdp: payload.sdp }),
			});
		},
		subscribe(listener) {
			listeners.add(listener);
			return () => listeners.delete(listener);
		},
	};

	function handleFrame(frame: CallFrame) {
		switch (frame.type) {
			case 'call:created':
				pendingInvite?.(frame.call_id);
				pendingInvite = null;
				break;
			case 'call:incoming':
				emit({
					type: 'incoming',
					callId: frame.call_id,
					conversationId: frame.conversation_id,
					callerId: frame.caller_id,
					callType: frame.call_type,
				});
				break;
			case 'call:joined':
				emit({ type: 'joined', callId: frame.call_id, participants: frame.participants });
				break;
			case 'call:participant_joined':
				emit({ type: 'participant-joined', callId: frame.call_id, userId: frame.user_id });
				break;
			case 'call:participant_left':
				emit({ type: 'participant-left', callId: frame.call_id, userId: frame.user_id });
				break;
			case 'call:rejected':
				emit({ type: 'rejected', callId: frame.call_id, userId: frame.user_id });
				break;
			case 'call:ended':
				emit({
					type: 'ended',
					callId: frame.call_id,
					reason: END_REASONS.includes(frame.reason as EndReason) ? (frame.reason as EndReason) : 'hangup',
				});
				break;
			case 'call:signal': {
				const payload = toPayload(frame);
				if (payload) emit({ type: 'signal', callId: frame.call_id, fromUserId: frame.from_user_id, payload });
				break;
			}
		}
	}

	return { signaling, handleFrame };
}
