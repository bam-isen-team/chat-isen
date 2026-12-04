import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

vi.mock('./client', async (importOriginal) => {
	const actual = await importOriginal<typeof import('./client')>();
	return {
		...actual,
		createWsTicket: vi.fn().mockResolvedValue({ ticket: 'test-ticket' }),
		websocketUrl: vi.fn().mockReturnValue('ws://localhost/ws'),
	};
});

import { ChatSocket, type ClientFrame } from './socket';

type Frame = Record<string, unknown> & { type: string };

const sockets: FakeWebSocket[] = [];

class FakeWebSocket {
	static OPEN = 1;
	readyState = 0;
	onopen: (() => void) | null = null;
	onmessage: ((event: { data: string }) => void) | null = null;
	onclose: ((event: { code: number }) => void) | null = null;
	readonly sent: Frame[] = [];

	constructor(_url: string) {
		sockets.push(this);
	}

	send(data: string) {
		this.sent.push(JSON.parse(data) as Frame);
	}

	open() {
		this.readyState = FakeWebSocket.OPEN;
		this.onopen?.();
	}

	receive(frame: Frame) {
		this.onmessage?.({ data: JSON.stringify(frame) });
	}

	drop() {
		this.readyState = 3;
		this.onclose?.({ code: 1006 });
	}

	close(code = 1000) {
		this.readyState = 3;
		this.onclose?.({ code });
	}
}

function createStorage() {
	const values = new Map<string, string>();
	return {
		getItem: (key: string) => values.get(key) ?? null,
		setItem: (key: string, value: string) => values.set(key, value),
		removeItem: (key: string) => values.delete(key),
		clear: () => values.clear(),
	};
}

async function settlePromises() {
	await Promise.resolve();
	await Promise.resolve();
}

describe('ChatSocket resilience', () => {
	let storage: ReturnType<typeof createStorage>;

	beforeEach(() => {
		sockets.length = 0;
		storage = createStorage();
		vi.useFakeTimers();
		vi.spyOn(Math, 'random').mockReturnValue(0);
		vi.stubGlobal('WebSocket', FakeWebSocket);
		vi.stubGlobal('localStorage', storage);
	});

	afterEach(() => {
		vi.restoreAllMocks();
		vi.unstubAllGlobals();
		vi.useRealTimers();
	});

	it('reconnects after an exponential delay', async () => {
		const statuses: string[] = [];
		const socket = new ChatSocket({
			onFrame: () => {},
			onStatus: (status) => statuses.push(status),
			onUnauthorized: () => {},
		});

		socket.start();
		await settlePromises();
		expect(sockets).toHaveLength(1);
		sockets[0].open();
		sockets[0].receive({ type: 'connection:ready' });
		sockets[0].drop();
		expect(statuses.at(-1)).toBe('reconnecting');

		await vi.advanceTimersByTimeAsync(999);
		expect(sockets).toHaveLength(1);
		await vi.advanceTimersByTimeAsync(1);
		await settlePromises();
		expect(sockets).toHaveLength(2);
		sockets[1].open();
		sockets[1].drop();
		await vi.advanceTimersByTimeAsync(1999);
		expect(sockets).toHaveLength(2);
		await vi.advanceTimersByTimeAsync(1);
		await settlePromises();
		expect(sockets).toHaveLength(3);
		socket.stop();
	});

	it('does not reconnect after the socket is stopped', async () => {
		const socket = new ChatSocket({
			onFrame: () => {},
			onStatus: () => {},
			onUnauthorized: () => {},
		});

		socket.start();
		await settlePromises();
		sockets[0].drop();
		socket.stop();
		await vi.advanceTimersByTimeAsync(30_000);
		await settlePromises();
		expect(sockets).toHaveLength(1);
	});

	it('keeps a message queued until ack and resends its same deduplication ID', async () => {
		const socket = new ChatSocket({
			onFrame: () => {},
			onStatus: () => {},
			onUnauthorized: () => {},
		});
		const message: ClientFrame = {
			type: 'message:send',
			conversation_id: 'conversation-1',
			content: 'hello',
			client_message_id: 'stable-client-id',
		};

		socket.send(message);
		socket.start();
		await settlePromises();
		sockets[0].open();
		sockets[0].receive({ type: 'connection:ready' });
		const firstSend = sockets[0].sent.find((frame) => frame.type === 'message:send');
		expect(firstSend?.client_message_id).toBe('stable-client-id');
		expect(JSON.parse(storage.getItem('chatisen.ws.outbound') ?? '[]')).toHaveLength(1);

		socket.send(message);
		expect(sockets[0].sent.filter((frame) => frame.type === 'message:send')).toHaveLength(1);
		sockets[0].drop();
		await vi.advanceTimersByTimeAsync(1000);
		await settlePromises();
		sockets[1].open();
		sockets[1].receive({ type: 'connection:ready' });
		const retriedSend = sockets[1].sent.find((frame) => frame.type === 'message:send');
		expect(retriedSend?.client_message_id).toBe('stable-client-id');

		sockets[1].receive({
			type: 'message:sent',
			message: {
				id: 'message-1',
				conversation_id: 'conversation-1',
				sender_id: 'sender-1',
				content: 'hello',
				client_message_id: 'stable-client-id',
				created_at: '2026-01-01T10:00:00Z',
				updated_at: '2026-01-01T10:00:00Z',
			},
		});
		expect(JSON.parse(storage.getItem('chatisen.ws.outbound') ?? '[]')).toHaveLength(0);
		socket.stop();
	});
});
