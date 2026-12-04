/**
 * Client HTTP de l'API ChatISEN (backend Rust).
 *
 * - L'access token (JWT court) est gardé en sessionStorage sous « access_token ».
 * - Le refresh token est un cookie HttpOnly posé par le backend sur /auth/refresh :
 *   le frontend ne le voit jamais, il appelle seulement POST /auth/refresh avec
 *   credentials: 'include' quand l'access token a expiré (réponse 401).
 */

export const API_BASE_URL = (import.meta.env.VITE_API_BASE_URL ?? '').replace(/\/$/, '');

const TOKEN_KEY = 'access_token';

// --- Types renvoyés par le backend ------------------------------------------

export interface User {
	id: string;
	username: string;
	email: string;
	display_name: string;
}

export interface AuthResponse {
	access_token: string;
	user: User;
}

/** Membre d'une conversation, tel qu'attendu dans le champ `participants`. */
export interface Participant {
	user_id: string;
	username: string;
	display_name: string;
	/** « admin » ou « member ». */
	role: string;
}

export interface Conversation {
	id: string;
	/** « private » (conversation directe) ou « group ». */
	kind: string;
	name: string | null;
	created_by: string | null;
	created_at: string;
	updated_at: string;
	/** Rôle de l'utilisateur courant : « admin » ou « member ». */
	role: string;
	/** Membres de la conversation (utilisateur courant compris), avec leur rôle. */
	participants?: Participant[];
}

export interface Message {
	id: string;
	conversation_id: string;
	sender_id: string | null;
	content: string;
	client_message_id?: string | null;
	created_at: string;
	updated_at: string;
}

export interface MessagesPage {
	/** Du plus ancien au plus récent. */
	messages: Message[];
	has_more: boolean;
	next_before_created_at: string | null;
	next_before_id: string | null;
}

export interface MessagesSincePage {
	messages: Message[];
	has_more: boolean;
	next_after_created_at: string | null;
	next_after_id: string | null;
}

export interface HistoryCursor {
	before_created_at: string;
	before_id: string;
}

/** Erreur HTTP de l'API, avec le message `{"error": "..."}` du backend. */
export class ApiError extends Error {
	constructor(
		public status: number,
		message: string,
	) {
		super(message);
		this.name = 'ApiError';
	}
}

/** La session est perdue (access token invalide et refresh impossible). */
export class UnauthorizedError extends ApiError {
	constructor() {
		super(401, 'unauthorized');
		this.name = 'UnauthorizedError';
	}
}

// --- Access token -----------------------------------------------------------

export function getAccessToken(): string | null {
	if (typeof sessionStorage === 'undefined') return null;
	return sessionStorage.getItem(TOKEN_KEY);
}

export function setAccessToken(token: string) {
	sessionStorage.setItem(TOKEN_KEY, token);
}

export function clearAccessToken() {
	sessionStorage.removeItem(TOKEN_KEY);
}

// Un seul refresh à la fois : les requêtes qui reçoivent 401 en même temps
// attendent le même appel (le backend fait tourner le refresh token à chaque usage).
let refreshInFlight: Promise<boolean> | null = null;

/** Demande un nouvel access token grâce au cookie de refresh. */
export function refreshAccessToken(): Promise<boolean> {
	if (!refreshInFlight) {
		refreshInFlight = fetch(`${API_BASE_URL}/auth/refresh`, {
			method: 'POST',
			credentials: 'include',
		})
			.then(async (response) => {
				if (!response.ok) return false;
				const result: AuthResponse = await response.json();
				setAccessToken(result.access_token);
				return true;
			})
			.catch(() => false)
			.finally(() => {
				refreshInFlight = null;
			});
	}
	return refreshInFlight;
}

async function errorFrom(response: Response): Promise<ApiError> {
	const body = (await response.json().catch(() => null)) as { error?: string } | null;
	return new ApiError(response.status, body?.error ?? `HTTP ${response.status}`);
}

/**
 * Requête authentifiée : ajoute « Authorization: Bearer », tente un refresh
 * sur 401 puis rejoue la requête une fois. Lève UnauthorizedError si la
 * session ne peut pas être restaurée.
 */
async function apiFetch<T>(path: string, init: RequestInit = {}): Promise<T> {
	const send = (token: string | null) => {
		const headers = new Headers(init.headers);
		if (token) headers.set('Authorization', `Bearer ${token}`);
		if (init.body && !headers.has('Content-Type')) headers.set('Content-Type', 'application/json');
		return fetch(`${API_BASE_URL}${path}`, { ...init, headers });
	};

	let response = await send(getAccessToken());
	if (response.status === 401) {
		if (!(await refreshAccessToken())) {
			clearAccessToken();
			throw new UnauthorizedError();
		}
		response = await send(getAccessToken());
		if (response.status === 401) {
			clearAccessToken();
			throw new UnauthorizedError();
		}
	}

	if (!response.ok) throw await errorFrom(response);
	if (response.status === 204) return undefined as T;
	return (await response.json()) as T;
}

// --- Endpoints --------------------------------------------------------------

export function getMe(signal?: AbortSignal) {
	return apiFetch<User>('/auth/me', { signal });
}

export function updateProfile(displayName: string) {
	return apiFetch<User>('/auth/me', {
		method: 'PATCH',
		body: JSON.stringify({ display_name: displayName }),
	});
}

export async function logout() {
	try {
		// Révoque la famille de refresh tokens et efface le cookie côté backend.
		await fetch(`${API_BASE_URL}/auth/logout`, { method: 'POST', credentials: 'include' });
	} catch {
		// Backend injoignable : la session locale est quand même effacée.
	}
	clearAccessToken();
}

/** Résultat de GET /users/search (champs publics, sans email). */
export interface UserSearchResult {
	id: string;
	username: string;
	display_name: string;
}

/** Recherche d'utilisateurs par morceau de nom (1 à 50 caractères, 20 résultats max). */
export function searchUsers(query: string, signal?: AbortSignal) {
	const params = new URLSearchParams({ q: query, limit: '8' });
	return apiFetch<UserSearchResult[]>(`/users/search?${params}`, { signal });
}

export function listConversations(signal?: AbortSignal) {
	return apiFetch<Conversation[]>('/conversations', { signal });
}

export function listMessages(conversationId: string, cursor?: HistoryCursor | null, limit = 50) {
	const params = new URLSearchParams({ limit: String(limit) });
	if (cursor) {
		params.set('before_created_at', cursor.before_created_at);
		params.set('before_id', cursor.before_id);
	}
	return apiFetch<MessagesPage>(`/conversations/${conversationId}/messages?${params}`);
}

export function listMessagesSince(conversationId: string, afterId: string, limit = 100) {
	const params = new URLSearchParams({ after_id: afterId, limit: String(limit) });
	return apiFetch<MessagesSincePage>(`/conversations/${conversationId}/messages/since?${params}`);
}

/** Envoi par REST : utilisé quand le WebSocket n'est pas connecté. */
export function sendMessageRest(conversationId: string, content: string, clientMessageId?: string) {
	return apiFetch<Message>(`/conversations/${conversationId}/messages`, {
		method: 'POST',
		body: JSON.stringify({ content, client_message_id: clientMessageId }),
	});
}

export function getConversation(conversationId: string) {
	return apiFetch<Conversation>(`/conversations/${conversationId}`);
}

// --- Gestion des groupes (admin du groupe, sauf quitter) --------------------

/** Renomme un groupe ; `null` efface le nom. Admin du groupe. */
export function renameGroup(conversationId: string, name: string | null) {
	return apiFetch<void>(`/conversations/${conversationId}`, {
		method: 'PATCH',
		body: JSON.stringify({ name }),
	});
}

/** Supprime un groupe et ses messages pour tous. Admin du groupe. */
export function deleteGroup(conversationId: string) {
	return apiFetch<void>(`/conversations/${conversationId}`, { method: 'DELETE' });
}

/** Quitte un groupe (tout membre ; le dernier admin doit d'abord en nommer un autre). */
export function leaveGroup(conversationId: string) {
	return apiFetch<void>(`/conversations/${conversationId}/leave`, { method: 'POST' });
}

/** Adds an existing user to a group. Admin of the group. */
export function addParticipant(conversationId: string, userId: string) {
	return apiFetch<void>(`/conversations/${conversationId}/participants`, {
		method: 'POST',
		body: JSON.stringify({ user_id: userId }),
	});
}

/** Retire un membre d'un groupe. Admin du groupe. */
export function removeParticipant(conversationId: string, userId: string) {
	return apiFetch<void>(`/conversations/${conversationId}/participants/${userId}`, {
		method: 'DELETE',
	});
}

/** Change le rôle d'un membre (`admin` ou `member`). Admin du groupe. */
export function changeParticipantRole(conversationId: string, userId: string, role: 'admin' | 'member') {
	return apiFetch<void>(`/conversations/${conversationId}/participants/${userId}`, {
		method: 'PATCH',
		body: JSON.stringify({ role }),
	});
}

export function createDirectConversation(userId: string) {
	return apiFetch<Conversation>('/conversations/direct', {
		method: 'POST',
		body: JSON.stringify({ user_id: userId }),
	});
}

export function createGroupConversation(name: string | null, participantIds: string[]) {
	return apiFetch<Conversation>('/conversations/groups', {
		method: 'POST',
		body: JSON.stringify({ name, participant_ids: participantIds }),
	});
}

export function createWsTicket() {
	return apiFetch<{ ticket: string; expires_in_seconds: number }>('/auth/ws-ticket', {
		method: 'POST',
	});
}

/** URL du WebSocket : même hôte que l'API, en ws:// ou wss://. */
export function websocketUrl(): string {
	const base = new URL(API_BASE_URL || window.location.origin, window.location.origin);
	base.protocol = base.protocol === 'https:' ? 'wss:' : 'ws:';
	base.pathname = `${base.pathname.replace(/\/$/, '')}/ws`;
	base.search = '';
	return base.toString();
}

/**
 * Serveurs ICE (STUN/TURN) d'un appel en cours, avec des identifiants TURN
 * temporaires (valables `ttl_seconds`). Réservé aux deux participants d'un appel
 * qui sonne ou est actif : 403 sinon, 409 une fois l'appel terminé.
 */
export interface IceServersResponse {
	ice_servers: { urls: string[]; username?: string; credential?: string }[];
	ttl_seconds: number;
}

export function getIceServers(callId: string) {
	return apiFetch<IceServersResponse>(`/calls/${encodeURIComponent(callId)}/ice-servers`);
}
