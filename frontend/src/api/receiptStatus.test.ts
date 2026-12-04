import { describe, expect, it } from 'vitest';
import {
	advanceMessageStatus,
	advanceReceiptMarker,
	mergeReceiptSnapshots,
	resolveMessageStatus,
	type ReceiptMarkerState,
} from './receiptStatus';

const firstMarker = { message_id: 'message-1', message_created_at: '2026-01-01T10:00:00Z' };
const secondMarker = { message_id: 'message-2', message_created_at: '2026-01-01T10:01:00Z' };

describe('receipt status resolution', () => {
	it('never downgrades a message state', () => {
		expect(advanceMessageStatus('READ', 'DELIVERED')).toBe('READ');
		expect(advanceMessageStatus('DELIVERED', 'SENT')).toBe('DELIVERED');
		expect(advanceMessageStatus('SENT', 'DELIVERED')).toBe('DELIVERED');
	});

	it('ignores stale receipt markers and resolves read above delivered', () => {
		let markers: ReceiptMarkerState = mergeReceiptSnapshots({}, [{
			conversation_id: 'conversation-1',
			user_id: 'recipient-1',
			delivered: secondMarker,
			read: secondMarker,
		}]);
		markers = advanceReceiptMarker(
			markers,
			'conversation-1',
			'recipient-1',
			'delivered',
			firstMarker,
		);

		expect(
			resolveMessageStatus(
				{
					id: secondMarker.message_id,
					created_at: secondMarker.message_created_at,
					sender_id: 'sender-1',
				},
				'sender-1',
				markers['conversation-1'],
			),
		).toBe('READ');
	});

	it('keeps a delivered message at SENT until a recipient marker reaches it', () => {
		expect(
			resolveMessageStatus(
				{
					id: firstMarker.message_id,
					created_at: firstMarker.message_created_at,
					sender_id: 'sender-1',
				},
				'sender-1',
				{},
			),
		).toBe('SENT');

		const markers = advanceReceiptMarker(
			{},
			'conversation-1',
			'recipient-1',
			'delivered',
			firstMarker,
		);
		expect(
			resolveMessageStatus(
				{
					id: firstMarker.message_id,
					created_at: firstMarker.message_created_at,
					sender_id: 'sender-1',
				},
				'sender-1',
				markers['conversation-1'],
			),
		).toBe('DELIVERED');
	});
});
