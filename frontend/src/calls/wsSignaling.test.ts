import { describe, expect, it, vi } from 'vitest';
import type { CallRecord, ClientFrame } from '../api/socket';
import type { SignalingEvent } from './types';
import { createWsSignaling, isCallFrame } from './wsSignaling';

const CALL_ID = '11111111-1111-4111-8111-111111111111';
const CONVERSATION_ID = '22222222-2222-4222-8222-222222222222';
const ALICE = 'aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa';
const BOB = 'bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb';

function call(patch: Partial<CallRecord> = {}): CallRecord {
	return {
		id: CALL_ID,
		conversation_id: CONVERSATION_ID,
		caller_id: ALICE,
		callee_id: BOB,
		call_type: 'video',
		status: 'ringing',
		started_at: '2026-12-03T14:00:00+00:00',
		answered_at: null,
		ended_at: null,
		end_reason: null,
		...patch,
	};
}

function setup() {
	const sent: ClientFrame[] = [];
	const events: SignalingEvent[] = [];
	const transport = createWsSignaling((frame) => {
		sent.push(frame);
		return true;
	});
	transport.signaling.subscribe((event) => events.push(event));
	return { ...transport, sent, events };
}

describe('wsSignaling (contrat backend des appels 1-à-1)', () => {
	it('reconnaît les trames call:* et webrtc:*', () => {
		expect(isCallFrame({ type: 'call:ringing', call: call() })).toBe(true);
		expect(isCallFrame({ type: 'webrtc:offer', call_id: CALL_ID, from_user_id: BOB, sdp: 'v=0' })).toBe(true);
		expect(isCallFrame({ type: 'presence:snapshot', online_user_ids: [] })).toBe(false);
	});

	it('invite avec target_user_id et call_type audio, puis résout sur call:ringing', async () => {
		const { signaling, handleFrame, sent } = setup();
		const pending = signaling.invite(CONVERSATION_ID, BOB, 'voice');
		expect(sent).toEqual([
			{ type: 'call:invite', conversation_id: CONVERSATION_ID, target_user_id: BOB, call_type: 'audio' },
		]);
		handleFrame({ type: 'call:ringing', call: call({ call_type: 'audio' }) });
		await expect(pending).resolves.toBe(CALL_ID);
	});

	it("ignore call:ringing dans un onglet qui n'a pas invité", () => {
		const { handleFrame, events } = setup();
		handleFrame({ type: 'call:ringing', call: call() });
		expect(events).toEqual([]);
	});

	it("rejette l'invitation sur une erreur busy sans call_id", async () => {
		const { signaling, handleError } = setup();
		const pending = signaling.invite(CONVERSATION_ID, BOB, 'video');
		expect(handleError({ code: 'busy' })).toBe(true);
		await expect(pending).rejects.toThrow(/déjà en appel/);
	});

	it("laisse au chat les erreurs sans rapport avec un appel", () => {
		const { handleError } = setup();
		expect(handleError({ code: 'resync_required' })).toBe(false);
		expect(handleError({ code: 'busy' })).toBe(false); // aucune invitation en attente
	});

	it("rejette l'invitation si le serveur ne répond pas", async () => {
		vi.useFakeTimers();
		try {
			const { signaling } = setup();
			const pending = signaling.invite(CONVERSATION_ID, BOB, 'video');
			vi.advanceTimersByTime(10_000);
			await expect(pending).rejects.toThrow(/pas répondu/);
		} finally {
			vi.useRealTimers();
		}
	});

	it('traduit call:invite en appel entrant (video → video, audio → voice)', () => {
		const { handleFrame, events } = setup();
		handleFrame({ type: 'call:invite', call: call({ call_type: 'audio' }) });
		expect(events).toEqual([
			{ type: 'incoming', callId: CALL_ID, conversationId: CONVERSATION_ID, callerId: ALICE, callType: 'voice' },
		]);
	});

	it("côté appelé : call:accept après notre acceptation → joined avec l'appelant", () => {
		const { signaling, handleFrame, events, sent } = setup();
		signaling.accept(CALL_ID);
		expect(sent).toEqual([{ type: 'call:accept', call_id: CALL_ID }]);
		handleFrame({ type: 'call:accept', call: call({ status: 'active' }) });
		expect(events).toEqual([{ type: 'joined', callId: CALL_ID, participants: [ALICE] }]);
	});

	it("côté appelant : call:accept → participant-joined avec l'appelé", async () => {
		const { signaling, handleFrame, events } = setup();
		const pending = signaling.invite(CONVERSATION_ID, BOB, 'video');
		handleFrame({ type: 'call:ringing', call: call() });
		await pending;
		handleFrame({ type: 'call:accept', call: call({ status: 'active' }) });
		expect(events).toEqual([{ type: 'participant-joined', callId: CALL_ID, userId: BOB }]);
	});

	it('autre onglet de l\'appelé : call:accept ou call:reject → answered_elsewhere', () => {
		const { handleFrame, events } = setup();
		handleFrame({ type: 'call:accept', call: call({ status: 'active' }) });
		handleFrame({ type: 'call:reject', call: call({ status: 'declined', end_reason: 'declined' }) });
		expect(events).toEqual([
			{ type: 'ended', callId: CALL_ID, reason: 'answered_elsewhere' },
			{ type: 'ended', callId: CALL_ID, reason: 'answered_elsewhere' },
		]);
	});

	it("côté appelant : call:reject → rejected par l'appelé", async () => {
		const { signaling, handleFrame, events } = setup();
		const pending = signaling.invite(CONVERSATION_ID, BOB, 'video');
		handleFrame({ type: 'call:ringing', call: call() });
		await pending;
		handleFrame({ type: 'call:reject', call: call({ status: 'declined', end_reason: 'declined' }) });
		expect(events).toEqual([{ type: 'rejected', callId: CALL_ID, userId: BOB }]);
	});

	it('call:missed → timeout ; call:hangup → raison du backend', () => {
		const { handleFrame, events } = setup();
		handleFrame({ type: 'call:missed', call: call({ status: 'missed', end_reason: 'timeout' }) });
		handleFrame({ type: 'call:hangup', call: call({ status: 'ended', end_reason: 'disconnected' }) });
		handleFrame({ type: 'call:hangup', call: call({ status: 'ended', end_reason: 'failed' }) });
		handleFrame({ type: 'call:hangup', call: call({ status: 'ended', end_reason: 'hangup' }) });
		expect(events.map((e) => (e.type === 'ended' ? e.reason : e.type))).toEqual([
			'timeout',
			'disconnected',
			'failed',
			'hangup',
		]);
	});

	it('envoie offer / answer / ICE au format webrtc:* sans destinataire', () => {
		const { signaling, sent } = setup();
		signaling.signal(CALL_ID, BOB, { kind: 'offer', sdp: 'v=0 offer' });
		signaling.signal(CALL_ID, BOB, { kind: 'answer', sdp: 'v=0 answer' });
		signaling.signal(CALL_ID, BOB, {
			kind: 'ice',
			candidate: { candidate: 'candidate:1 1 udp 1 192.0.2.1 5000 typ host', sdpMid: '0', sdpMLineIndex: 0 },
		});
		expect(sent).toEqual([
			{ type: 'webrtc:offer', call_id: CALL_ID, sdp: 'v=0 offer' },
			{ type: 'webrtc:answer', call_id: CALL_ID, sdp: 'v=0 answer' },
			{
				type: 'webrtc:ice-candidate',
				call_id: CALL_ID,
				candidate: 'candidate:1 1 udp 1 192.0.2.1 5000 typ host',
				sdp_mid: '0',
				sdp_mline_index: 0,
			},
		]);
	});

	it('reçoit offer et ICE ; ignore le candidat vide de fin de collecte', () => {
		const { handleFrame, events } = setup();
		handleFrame({ type: 'webrtc:offer', call_id: CALL_ID, from_user_id: ALICE, sdp: 'v=0' });
		handleFrame({
			type: 'webrtc:ice-candidate',
			call_id: CALL_ID,
			from_user_id: ALICE,
			candidate: 'candidate:1',
			sdp_mid: '0',
			sdp_mline_index: 0,
		});
		handleFrame({
			type: 'webrtc:ice-candidate',
			call_id: CALL_ID,
			from_user_id: ALICE,
			candidate: '',
			sdp_mid: null,
			sdp_mline_index: null,
		});
		expect(events).toEqual([
			{ type: 'signal', callId: CALL_ID, fromUserId: ALICE, payload: { kind: 'offer', sdp: 'v=0' } },
			{
				type: 'signal',
				callId: CALL_ID,
				fromUserId: ALICE,
				payload: { kind: 'ice', candidate: { candidate: 'candidate:1', sdpMid: '0', sdpMLineIndex: 0 } },
			},
		]);
	});

	it('hangup envoie la raison (failed) ; une erreur sur un appel suivi le termine une seule fois', () => {
		const { signaling, handleError, events, sent } = setup();
		signaling.accept(CALL_ID);
		expect(handleError({ code: 'invalid_state', call_id: CALL_ID })).toBe(true);
		expect(sent[sent.length - 1]).toEqual({ type: 'call:hangup', call_id: CALL_ID, reason: 'failed' });
		expect(events).toEqual([{ type: 'ended', callId: CALL_ID, reason: 'failed' }]);
		// L'erreur en retour du raccrochage ne relance rien.
		expect(handleError({ code: 'invalid_state', call_id: CALL_ID })).toBe(true);
		expect(sent).toHaveLength(2);
		expect(events).toHaveLength(1);
	});
});
