export type MessageStatus = 'SENT' | 'DELIVERED' | 'READ';
export type ReceiptKind = 'delivered' | 'read';

export interface ReceiptMarker {
	message_id: string;
	message_created_at: string;
}

export interface ParticipantReceiptMarkers {
	conversation_id: string;
	user_id: string;
	delivered: ReceiptMarker | null;
	read: ReceiptMarker | null;
}

export interface ParticipantReceiptState {
	delivered: ReceiptMarker | null;
	read: ReceiptMarker | null;
}

export type ReceiptMarkerState = Record<string, Record<string, ParticipantReceiptState>>;

const STATUS_RANK: Record<MessageStatus, number> = {
	SENT: 0,
	DELIVERED: 1,
	READ: 2,
};

function comparePositions(a: ReceiptMarker, b: ReceiptMarker): number {
	const timeDifference = Date.parse(a.message_created_at) - Date.parse(b.message_created_at);
	if (Number.isFinite(timeDifference) && timeDifference !== 0) return timeDifference;
	return a.message_id.localeCompare(b.message_id);
}

function advanceMarker(current: ReceiptMarker | null, incoming: ReceiptMarker): ReceiptMarker {
	return current && comparePositions(incoming, current) <= 0 ? current : incoming;
}

export function advanceMessageStatus(current: MessageStatus, incoming: MessageStatus): MessageStatus {
	return STATUS_RANK[incoming] > STATUS_RANK[current] ? incoming : current;
}

export function mergeReceiptSnapshots(
	current: ReceiptMarkerState,
	snapshots: ParticipantReceiptMarkers[],
): ReceiptMarkerState {
	return snapshots.reduce((state, snapshot) => {
		const participants = state[snapshot.conversation_id] ?? {};
		const existing = participants[snapshot.user_id] ?? { delivered: null, read: null };
		const delivered = snapshot.delivered ? advanceMarker(existing.delivered, snapshot.delivered) : existing.delivered;
		const read = snapshot.read ? advanceMarker(existing.read, snapshot.read) : existing.read;
		if (delivered === existing.delivered && read === existing.read) return state;
		return {
			...state,
			[snapshot.conversation_id]: {
				...participants,
				[snapshot.user_id]: { delivered, read },
			},
		};
	}, current);
}

export function advanceReceiptMarker(
	current: ReceiptMarkerState,
	conversationId: string,
	userId: string,
	kind: ReceiptKind,
	incoming: ReceiptMarker,
): ReceiptMarkerState {
	return mergeReceiptSnapshots(current, [{
		conversation_id: conversationId,
		user_id: userId,
		delivered: kind === 'delivered' ? incoming : null,
		read: kind === 'read' ? incoming : null,
	}]);
}

export function resolveMessageStatus(
	message: { id: string; created_at: string; sender_id: string | null },
	currentUserId: string | undefined,
	participants: Record<string, ParticipantReceiptState> | undefined,
): MessageStatus | null {
	if (!currentUserId || message.sender_id !== currentUserId) return null;

	let status: MessageStatus = 'SENT';
	const position = { message_id: message.id, message_created_at: message.created_at };
	for (const [userId, markers] of Object.entries(participants ?? {})) {
		if (userId === currentUserId) continue;
		if (markers.delivered && comparePositions(position, markers.delivered) <= 0) {
			status = advanceMessageStatus(status, 'DELIVERED');
		}
		if (markers.read && comparePositions(position, markers.read) <= 0) {
			status = advanceMessageStatus(status, 'READ');
		}
	}
	return status;
}
