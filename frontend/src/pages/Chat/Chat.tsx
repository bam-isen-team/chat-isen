import type { TargetedSubmitEvent } from 'preact';
import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from 'preact/hooks';
import { useLocation } from 'preact-iso';
import './Chat.css';
import { Header } from '../../components/Header';
import { NewConversationForm } from './NewConversationForm';
import { type GroupActions, MembersPanel, participantName, type PresenceMap } from './MembersPanel';
import {
	ApiError,
	addParticipant,
	changeParticipantRole,
	clearAccessToken,
	type Conversation,
	deleteGroup,
	getAccessToken,
	getConversation,
	getMe,
	type HistoryCursor,
	listConversations,
	listMessages,
	leaveGroup,
	listMessagesSince,
	type Message,
	refreshAccessToken,
	removeParticipant,
	renameGroup,
	sendMessageRest,
	UnauthorizedError,
	type User,
} from '../../api/client';
import { ChatSocket, type ServerFrame, type SocketStatus } from '../../api/socket';
import {
	CallButtons,
	CallLayer,
	callsMode,
	createFakeSignaling,
	createWsSignaling,
	isCallFrame,
	loadIceServers,
	useCall,
} from '../../calls';
import {
	advanceReceiptMarker,
	mergeReceiptSnapshots,
	resolveMessageStatus,
	type ReceiptMarkerState,
} from '../../api/receiptStatus';
import { isInBackground, showMessageNotification, useSettings } from '../../settings';

/** Historique chargé d'une conversation (messages du plus ancien au plus récent). */
interface Thread {
	messages: Message[];
	hasMore: boolean;
	cursor: HistoryCursor | null;
	status: 'loading' | 'loaded' | 'error';
	loadingOlder: boolean;
}

const MESSAGE_MAX = 4000;
const WS_ERRORS: Record<string, string> = {
	invalid_event: 'Message refusé par le serveur.',
	invalid_request: 'Message invalide (1 à 4000 caractères).',
	unauthorized: 'Session expirée.',
	forbidden: 'Vous ne faites pas partie de cette conversation.',
	conflict: 'Conflit côté serveur, réessayez.',
	internal_error: 'Erreur du serveur, réessayez.',
};

/** Messages du backend (en anglais) → texte français pour les actions de groupe. */
function describeGroupError(error: unknown): string {
	if (!(error instanceof ApiError)) return 'Action impossible : serveur injoignable.';
	if (error.message === 'a group must retain at least one administrator') {
		return 'Un groupe doit garder au moins un administrateur.';
	}
	if (error.message.startsWith('promote another member')) {
		return "Nommez d'abord un autre administrateur avant de quitter le groupe.";
	}
	if (error.status === 403) return "Action réservée aux administrateurs du groupe, ou vous n'en faites plus partie.";
	return `Action impossible : ${error.message}`;
}

// --- Utilitaires ------------------------------------------------------------

/** Fusionne sans doublon et trie par date (tri stable : l'ordre d'arrivée départage). */
function mergeMessages(existing: Message[], incoming: Message[]): Message[] {
	if (incoming.length === 0) return existing;
	const known = new Set(existing.map((m) => m.id));
	const added = incoming.filter((m) => !known.has(m.id));
	if (added.length === 0) return existing;
	return [...existing, ...added].sort(
		(a, b) => Date.parse(a.created_at) - Date.parse(b.created_at),
	);
}

function sortConversations(list: Conversation[]): Conversation[] {
	return [...list].sort((a, b) => Date.parse(b.updated_at) - Date.parse(a.updated_at));
}

/** Icône et libellé qui distinguent une conversation privée d'un groupe. */
function KindBadge({ kind }: { kind: string }) {
	const isGroup = kind === 'group';
	return (
		<span class={isGroup ? 'chat-kind is-group' : 'chat-kind is-private'}>
			<svg aria-hidden="true" viewBox="0 0 24 24" width="16" height="16">
				{isGroup ? (
					<>
						<circle cx="9" cy="8" r="3.5" fill="currentColor" />
						<path d="M2 20a7 7 0 0 1 14 0z" fill="currentColor" />
						<circle cx="17" cy="9" r="2.8" fill="currentColor" opacity="0.7" />
						<path d="M15.5 14.2A6 6 0 0 1 22 20h-4.5a8.5 8.5 0 0 0-2-5.8z" fill="currentColor" opacity="0.7" />
					</>
				) : (
					<>
						<circle cx="12" cy="8" r="4" fill="currentColor" />
						<path d="M4 21a8 8 0 0 1 16 0z" fill="currentColor" />
					</>
				)}
			</svg>
			<span class="chat-kind-label">{isGroup ? 'Groupe' : 'Privé'}</span>
		</span>
	);
}

function conversationTitle(c: Conversation, myId: string | undefined): string {
	if (c.name) return c.name;
	// Conversation directe : le nom de l'autre participant, si le backend le fournit.
	const other = c.participants?.find((p) => p.user_id !== myId);
	if (c.kind !== 'group' && other) return participantName(other);
	return c.kind === 'group' ? 'Groupe sans nom' : 'Conversation privée';
}

function senderLabel(message: Message, conversation: Conversation | null): string {
	if (!message.sender_id) return 'Compte supprimé';
	const sender = conversation?.participants?.find((p) => p.user_id === message.sender_id);
	if (sender) return participantName(sender);
	// Absent de la liste : la personne a quitté ou a été retirée du groupe.
	return 'Ancien membre';
}

function formatTime(iso: string): string {
	const date = new Date(iso);
	const time = date.toLocaleTimeString('fr-FR', { hour: '2-digit', minute: '2-digit' });
	if (date.toDateString() === new Date().toDateString()) return time;
	return `${date.toLocaleDateString('fr-FR', { day: '2-digit', month: '2-digit' })} ${time}`;
}

// --- Page -------------------------------------------------------------------

export function Chat() {
	const { route } = useLocation();

	const { settings, loaded: settingsLoaded } = useSettings();
	const [user, setUser] = useState<User | null>(null);
	const [conversations, setConversations] = useState<Conversation[]>([]);
	const [listStatus, setListStatus] = useState<'loading' | 'loaded' | 'error'>('loading');
	const [threads, setThreads] = useState<Record<string, Thread>>({});
	const [activeId, setActiveId] = useState<string | null>(null);
	const [unread, setUnread] = useState<Record<string, number>>({});
	/** Durable delivery/read positions: conversation → participant → marker. */
	const [receiptMarkers, setReceiptMarkers] = useState<ReceiptMarkerState>({});
	const [socketStatus, setSocketStatus] = useState<SocketStatus>('connecting');
	/** Présence des autres utilisateurs (null tant que le serveur n'en envoie pas). */
	const [presence, setPresence] = useState<PresenceMap>(null);
	/** Panneau des membres ouvert (seulement utile sur petit écran : toujours visible sur grand écran). */
	const [membersOpen, setMembersOpen] = useState(false);
	const [errorMessage, setErrorMessage] = useState('');
	/** Information passagère (par ex. « Vous avez été retiré du groupe »). */
	const [notice, setNotice] = useState('');
	const [draft, setDraft] = useState('');
	const [pendingMessages, setPendingMessages] = useState<Message[]>([]);
	const [isSending, setIsSending] = useState(false);
	const [creationMode, setCreationMode] = useState<'direct' | 'group' | null>(null);
	// Sur mobile, une seule colonne est visible : la liste ou la conversation.
	// Sur bureau, cette valeur n'a aucun effet (les deux colonnes restent affichées).
	const [mobileView, setMobileView] = useState<'list' | 'conversation'>('list');

	const backButtonRef = useRef<HTMLButtonElement>(null);
	const membersToggleRef = useRef<HTMLButtonElement>(null);
	const membersCloseRef = useRef<HTMLButtonElement>(null);
	const activeConversationRef = useRef<HTMLButtonElement>(null);
	const messagesRef = useRef<HTMLUListElement>(null);
	const socketRef = useRef<ChatSocket | null>(null);
	// Signalisation des appels : trames call:* du WebSocket, ou faux serveur local en développement.
	const callTransport = useMemo(
		() =>
			callsMode === 'fake'
				? { signaling: createFakeSignaling(), handleFrame: undefined, handleError: undefined }
				: createWsSignaling((frame) => socketRef.current?.send(frame) ?? false),
		[],
	);

	// Copies à jour de l'état, lues par les callbacks du WebSocket.
	const userRef = useRef<User | null>(null);
	const activeIdRef = useRef<string | null>(null);
	const threadsRef = useRef<Record<string, Thread>>({});
	const conversationIdsRef = useRef<Set<string>>(new Set());
	const conversationsRef = useRef<Conversation[]>([]);
	conversationsRef.current = conversations;
	const settingsRef = useRef(settings);
	settingsRef.current = settings;
	/** Ouvre une conversation depuis une notification (la fonction change à chaque rendu). */
	const openConversationRef = useRef<(id: string) => void>(() => {});
	userRef.current = user;
	activeIdRef.current = activeId;
	threadsRef.current = threads;
	conversationIdsRef.current = new Set(conversations.map((c) => c.id));

	/** Accusé de lecture déjà envoyé, par conversation (évite les doublons). */
	const lastReadSentRef = useRef<Record<string, string>>({});
	/** Défilement à appliquer après le prochain rendu de la liste de messages. */
	const pendingScrollRef = useRef<{ kind: 'bottom' } | { kind: 'preserve'; height: number } | null>(
		null,
	);
	const stickToBottomRef = useRef(true);

	const active = conversations.find((c) => c.id === activeId) ?? null;
	const activeThread = activeId ? threads[activeId] : undefined;

	// --- Appels audio / vidéo ---------------------------------------------------

	const participantLabel = (userId: string): string => {
		for (const c of conversationsRef.current) {
			const p = c.participants?.find((x) => x.user_id === userId);
			if (p) return participantName(p);
		}
		return 'Participant';
	};
	const titleOfConversation = (id: string): string => {
		const c = conversationsRef.current.find((x) => x.id === id);
		return c ? conversationTitle(c, userRef.current?.id) : 'Appel';
	};
	const call = useCall({
		signaling: callTransport.signaling,
		loadIceServers,
		socketOpen: callsMode === 'fake' || socketStatus === 'open',
		// Le backend fait expirer la sonnerie à 30 s (call:missed) ; filet local un peu plus long.
		ringTimeoutMs: callsMode === 'fake' ? 30_000 : 35_000,
		nameOf: participantLabel,
		onIncoming: (info) => {
			// Onglet en arrière-plan : notification du navigateur (si activée dans les réglages).
			if (settingsRef.current.notifications && isInBackground()) {
				showMessageNotification({
					title: 'Appel entrant',
					body: `${participantLabel(info.callerId)} vous appelle (${info.callType === 'video' ? 'vidéo' : 'audio'}).`,
					tag: `call-${info.callId}`,
					onClick: () => openConversationRef.current(info.conversationId),
				});
			}
		},
	});
	const callBusy = call.state.phase !== 'idle';
	// Appels 1-à-1 seulement (règle du backend) : conversation privée à deux membres.
	const callTarget =
		active?.kind === 'private' && active.participants?.length === 2
			? active.participants.find((p) => p.user_id !== user?.id)?.user_id
			: undefined;

	// --- Session ------------------------------------------------------------

	const handleUnauthorized = useCallback(() => {
		socketRef.current?.stop();
		clearAccessToken();
		route('/');
	}, [route]);

	/** Redirige vers le login si l'erreur signifie « session perdue ». */
	const isUnauthorized = useCallback(
		(error: unknown) => {
			if (error instanceof UnauthorizedError) {
				handleUnauthorized();
				return true;
			}
			return false;
		},
		[handleUnauthorized],
	);

	const updateThread = useCallback((id: string, update: (t: Thread) => Thread) => {
		setThreads((all) => (all[id] ? { ...all, [id]: update(all[id]) } : all));
	}, []);

	const handleProfileUpdated = useCallback((updatedUser: User) => {
		setUser(updatedUser);
		userRef.current = updatedUser;
		setConversations((list) =>
			list.map((conversation) =>
				conversation.participants
					? {
							...conversation,
							participants: conversation.participants.map((participant) =>
								participant.user_id === updatedUser.id
									? {
											...participant,
											username: updatedUser.username,
											display_name: updatedUser.display_name,
										}
									: participant,
							),
						}
					: conversation,
			),
		);
	}, []);

	/** Ajoute ou remplace une conversation (création, ou mise à jour de groupe en direct). */
	const upsertConversation = useCallback((conversation: Conversation) => {
		setConversations((list) =>
			sortConversations([conversation, ...list.filter((c) => c.id !== conversation.id)]),
		);
		conversationIdsRef.current.add(conversation.id);
	}, []);

	/** Retire une conversation de l'écran (retrait, départ ou suppression du groupe). */
	const dropConversation = useCallback((id: string, text?: string) => {
		setConversations((list) => list.filter((c) => c.id !== id));
		setThreads((all) => {
			if (!(id in all)) return all;
			const { [id]: _removed, ...rest } = all;
			return rest;
		});
		setUnread((u) => {
			if (!(id in u)) return u;
			const { [id]: _removed, ...rest } = u;
			return rest;
		});
		conversationIdsRef.current.delete(id);
		if (activeIdRef.current === id) {
			activeIdRef.current = null;
			setActiveId(null);
			setMobileView('list');
			setMembersOpen(false);
		}
		if (text) setNotice(text);
	}, []);

	// --- Chargements REST ---------------------------------------------------

	const refreshConversations = useCallback(async () => {
		try {
			const list = await listConversations();
			// Les conversations créées depuis la connexion ne sont pas encore des
			// « rooms » du WebSocket : on s'y abonne.
			for (const c of list) {
				if (!conversationIdsRef.current.has(c.id)) {
					socketRef.current?.send({ type: 'conversation:subscribe', conversation_id: c.id });
				}
			}
			setConversations(sortConversations(list));
			setListStatus('loaded');
		} catch (error) {
			if (isUnauthorized(error)) return;
			setListStatus((status) => (status === 'loaded' ? status : 'error'));
		}
	}, [isUnauthorized]);

	const loadInitialMessages = useCallback(
		async (id: string) => {
			setThreads((all) => ({
				...all,
				[id]: { messages: [], hasMore: false, cursor: null, status: 'loading', loadingOlder: false },
			}));
			try {
				const page = await listMessages(id);
				pendingScrollRef.current = { kind: 'bottom' };
				updateThread(id, (t) => ({
					// Des messages reçus par WebSocket pendant le chargement sont conservés.
					messages: mergeMessages(page.messages, t.messages),
					hasMore: page.has_more,
					cursor:
						page.next_before_created_at && page.next_before_id
							? { before_created_at: page.next_before_created_at, before_id: page.next_before_id }
							: null,
					status: 'loaded',
					loadingOlder: false,
				}));
			} catch (error) {
				if (isUnauthorized(error)) return;
				updateThread(id, (t) => ({ ...t, status: 'error' }));
			}
		},
		[isUnauthorized, updateThread],
	);

	async function loadOlderMessages() {
		if (!activeId || !activeThread?.cursor || activeThread.loadingOlder) return;
		const id = activeId;
		const cursor = activeThread.cursor;
		updateThread(id, (t) => ({ ...t, loadingOlder: true }));
		try {
			const page = await listMessages(id, cursor);
			pendingScrollRef.current = {
				kind: 'preserve',
				height: messagesRef.current?.scrollHeight ?? 0,
			};
			updateThread(id, (t) => ({
				...t,
				messages: mergeMessages(page.messages, t.messages),
				hasMore: page.has_more,
				cursor:
					page.next_before_created_at && page.next_before_id
						? { before_created_at: page.next_before_created_at, before_id: page.next_before_id }
						: null,
				loadingOlder: false,
			}));
		} catch (error) {
			if (isUnauthorized(error)) return;
			updateThread(id, (t) => ({ ...t, loadingOlder: false }));
			setErrorMessage('Impossible de charger les messages précédents.');
		}
	}

	/** Récupère les messages manqués (reconnexion ou resync_required). */
	const catchUp = useCallback(
		async (id: string) => {
			const thread = threadsRef.current[id];
			if (!thread || thread.status !== 'loaded') return;
			let afterId = thread.messages[thread.messages.length - 1]?.id;
			if (!afterId) {
				// Conversation vide au chargement : on recharge simplement la première page.
				await loadInitialMessages(id);
				return;
			}
			try {
				const missed: Message[] = [];
				for (;;) {
					const page = await listMessagesSince(id, afterId);
					missed.push(...page.messages);
					if (!page.has_more || !page.next_after_id) break;
					afterId = page.next_after_id;
				}
				if (missed.length === 0) return;
				updateThread(id, (t) => ({ ...t, messages: mergeMessages(t.messages, missed) }));
				for (const message of missed) {
					if (message.sender_id !== userRef.current?.id) {
						socketRef.current?.send({
							type: 'message:delivered',
							conversation_id: id,
							message_id: message.id,
						});
					}
				}
				const fromOthers = missed.filter((m) => m.sender_id !== userRef.current?.id).length;
				if (fromOthers > 0 && id !== activeIdRef.current) {
					setUnread((u) => ({ ...u, [id]: (u[id] ?? 0) + fromOthers }));
				}
			} catch (error) {
				isUnauthorized(error);
			}
		},
		[isUnauthorized, loadInitialMessages, updateThread],
	);

	// --- Événements temps réel ---------------------------------------------

	const handleIncomingMessage = useCallback(
		(message: Message) => {
			const id = message.conversation_id;
			const me = userRef.current?.id;
			const isMine = message.sender_id === me;

			if (isMine && message.client_message_id) {
				setPendingMessages((pending) =>
					pending.filter((item) => item.client_message_id !== message.client_message_id),
				);
				socketRef.current?.confirmSent(id, message.client_message_id);
			}

			if (!conversationIdsRef.current.has(id)) void refreshConversations();

			setConversations((list) =>
				sortConversations(
					list.map((c) =>
						c.id === id && Date.parse(message.created_at) > Date.parse(c.updated_at)
							? { ...c, updated_at: message.created_at }
							: c,
					),
				),
			);

			if (id === activeIdRef.current && (isMine || stickToBottomRef.current)) {
				pendingScrollRef.current = { kind: 'bottom' };
			}
			updateThread(id, (t) => ({ ...t, messages: mergeMessages(t.messages, [message]) }));

			if (isMine) return;

			// Notification du navigateur, seulement si l'utilisateur ne regarde pas le chat.
			if (settingsRef.current.notifications && isInBackground()) {
				const conversation = conversationsRef.current.find((c) => c.id === id);
				const sender = conversation?.participants?.find((p) => p.user_id === message.sender_id);
				const senderName = sender ? participantName(sender) : 'Nouveau message';
				const title =
					conversation?.kind === 'group'
						? `${conversationTitle(conversation, me)} · ${senderName}`
						: senderName;
				showMessageNotification({
					title,
					body: message.content,
					tag: id,
					onClick: () => openConversationRef.current(id),
				});
			}

			const isVisible = id === activeIdRef.current && document.visibilityState === 'visible';
			if (!isVisible) {
				// Le message est arrivé sur l'appareil mais n'est pas encore lu.
				socketRef.current?.send({ type: 'message:delivered', conversation_id: id, message_id: message.id });
				setUnread((u) => ({ ...u, [id]: (u[id] ?? 0) + 1 }));
			}
			// Sinon, l'effet « accusé de lecture » plus bas envoie message:read.
		},
		[refreshConversations, updateThread],
	);

	const handleFrame = useCallback(
		(frame: ServerFrame) => {
			if (isCallFrame(frame)) {
				callTransport.handleFrame?.(frame);
				return;
			}
			switch (frame.type) {
				case 'conversations:subscribed':
					// Connexion (ou reconnexion) établie : on rattrape ce qui a pu être manqué.
					setReceiptMarkers((current) =>
						mergeReceiptSnapshots(current, frame.receipt_markers ?? []),
					);
					void refreshConversations();
					for (const id of Object.keys(threadsRef.current)) void catchUp(id);
					break;
				case 'message:new':
				case 'message:sent':
					handleIncomingMessage(frame.message);
					break;
				case 'message:read':
				case 'message:delivered':
					if (frame.user_id === userRef.current?.id) break;
					setReceiptMarkers((current) =>
						advanceReceiptMarker(
							current,
							frame.conversation_id,
							frame.user_id,
							frame.type === 'message:read' ? 'read' : 'delivered',
							{
								message_id: frame.message_id,
								message_created_at: frame.message_created_at,
							},
						),
					);
					break;
				case 'conversation:created':
					upsertConversation(frame.conversation);
					// Le serveur abonne déjà la room ; on confirme sans risque.
					socketRef.current?.send({
						type: 'conversation:subscribe',
						conversation_id: frame.conversation.id,
					});
					break;
				case 'conversation:updated':
					upsertConversation(frame.conversation);
					break;
				case 'conversation:removed': {
					const removed = conversationsRef.current.find((c) => c.id === frame.conversation_id);
					const title = removed ? conversationTitle(removed, userRef.current?.id) : 'la conversation';
					dropConversation(
						frame.conversation_id,
						removed?.kind === 'group'
							? `Vous ne faites plus partie du groupe « ${title} ».`
							: undefined,
					);
					break;
				}
				case 'presence:snapshot':
					setPresence(Object.fromEntries(frame.online_user_ids.map((id) => [id, 'online' as const])));
					break;
				case 'presence:update':
					setPresence((current) => ({ ...current, [frame.user_id]: frame.status }));
					break;
				case 'error':
					// Erreurs des commandes d'appel : gérées par l'appel, pas affichées dans le chat.
					if (callTransport.handleError?.(frame)) break;
					if (frame.code === 'resync_required') {
						for (const id of Object.keys(threadsRef.current)) void catchUp(id);
					} else if (frame.code !== 'unauthorized') {
						setErrorMessage(WS_ERRORS[frame.code] ?? `Erreur : ${frame.code}`);
					}
					break;
				default:
					break;
			}
		},
		[callTransport, catchUp, dropConversation, handleIncomingMessage, refreshConversations, upsertConversation],
	);

	// --- Démarrage : session, profil, conversations, WebSocket --------------

	useEffect(() => {
		let cancelled = false;
		let socket: ChatSocket | null = null;
		let currentUserId: string | null = null;

		(async () => {
			// Pas d'access token (nouvel onglet) : on tente le cookie de refresh.
			if (!getAccessToken() && !(await refreshAccessToken())) {
				if (!cancelled) handleUnauthorized();
				return;
			}
			try {
				const me = await getMe();
				if (cancelled) return;
				setUser(me);
				userRef.current = me;
				currentUserId = me.id;
			} catch (error) {
				if (isUnauthorized(error)) return;
				if (!cancelled) setErrorMessage('Impossible de charger le profil.');
				return;
			}
			if (cancelled || !currentUserId) return;
			await refreshConversations();
			if (cancelled) return;
			socket = new ChatSocket({
				onFrame: (frame) => handleFrame(frame),
				onStatus: (status) => {
					if (status !== 'open') lastReadSentRef.current = {};
					if (!cancelled) setSocketStatus(status);
				},
				onUnauthorized: () => !cancelled && handleUnauthorized(),
			}, currentUserId);
			socketRef.current = socket;
			socket.start();
		})();

		return () => {
			cancelled = true;
			socket?.stop();
			if (socketRef.current === socket) socketRef.current = null;
		};
		// Une seule connexion pour toute la durée de la page.
		// eslint-disable-next-line react-hooks/exhaustive-deps
	}, []);

	// Panneau des membres : ouvert par défaut sur grand écran si le réglage le demande
	// (appliqué une seule fois, quand les réglages enregistrés sont lus).
	const membersDefaultApplied = useRef(false);
	useEffect(() => {
		if (!settingsLoaded || membersDefaultApplied.current) return;
		membersDefaultApplied.current = true;
		if (settings.membersPanelDefault && window.matchMedia('(min-width: 1025px)').matches) {
			setMembersOpen(true);
		}
	}, [settingsLoaded, settings.membersPanelDefault]);

	// Les nouvelles conversations arrivent par conversation:created ; la liste est
	// relue à chaque (re)connexion du WebSocket (conversations:subscribed).

	// Efface l'information passagère après quelques secondes.
	useEffect(() => {
		if (!notice) return;
		const timer = setTimeout(() => setNotice(''), 8000);
		return () => clearTimeout(timer);
	}, [notice]);

	// Ouvre la conversation la plus récente sur bureau.
	useEffect(() => {
		if (activeId || conversations.length === 0) return;
		if (window.matchMedia('(max-width: 768px)').matches) return;
		openConversation(conversations[0].id, false);
		// eslint-disable-next-line react-hooks/exhaustive-deps
	}, [conversations, activeId]);

	// Accusé de lecture : dernier message reçu de la conversation affichée.
	const mobileViewRef = useRef(mobileView);
	mobileViewRef.current = mobileView;
	const markActiveAsRead = useCallback(() => {
		const id = activeIdRef.current;
		const thread = id ? threadsRef.current[id] : undefined;
		if (!id || !thread || document.visibilityState !== 'visible') return;
		if (mobileViewRef.current === 'list' && window.matchMedia('(max-width: 768px)').matches) return;
		const me = userRef.current?.id;
		const last = [...thread.messages].reverse().find((m) => m.sender_id !== me);
		if (!last || lastReadSentRef.current[id] === last.id) return;
		if (socketRef.current?.send({ type: 'message:read', conversation_id: id, message_id: last.id })) {
			lastReadSentRef.current[id] = last.id;
		}
	}, []);
	useEffect(() => {
		markActiveAsRead();
	}, [activeId, activeThread?.messages.length, socketStatus, mobileView, user, markActiveAsRead]);

	useEffect(() => {
		document.addEventListener('visibilitychange', markActiveAsRead);
		return () => document.removeEventListener('visibilitychange', markActiveAsRead);
	}, [markActiveAsRead]);

	// --- Défilement ---------------------------------------------------------

	useLayoutEffect(() => {
		const list = messagesRef.current;
		const pending = pendingScrollRef.current;
		if (!list || !pending) return;
		pendingScrollRef.current = null;
		if (pending.kind === 'bottom') {
			list.scrollTop = list.scrollHeight;
			stickToBottomRef.current = true;
		} else {
			// Messages anciens ajoutés en haut : on garde la position de lecture.
			list.scrollTop += list.scrollHeight - pending.height;
		}
	});

	function handleScroll() {
		const list = messagesRef.current;
		if (!list) return;
		stickToBottomRef.current = list.scrollHeight - list.scrollTop - list.clientHeight < 80;
	}

	// --- Navigation (mobile) ------------------------------------------------

	// Sur mobile, le focus suit l'écran affiché (le bouton retour n'est visible qu'en mobile).
	const isFirstRender = useRef(true);
	useEffect(() => {
		if (isFirstRender.current) {
			isFirstRender.current = false;
			return;
		}
		if (!window.matchMedia('(max-width: 768px)').matches) return; // bureau : on ne déplace pas le focus
		if (mobileView === 'conversation') backButtonRef.current?.focus();
		else activeConversationRef.current?.focus();
	}, [mobileView]);

	function openConversation(id: string, showOnMobile = true) {
		setActiveId(id);
		activeIdRef.current = id;
		setErrorMessage('');
		setUnread((u) => (u[id] ? { ...u, [id]: 0 } : u));
		pendingScrollRef.current = { kind: 'bottom' };
		if (showOnMobile) setMobileView('conversation');
		const thread = threadsRef.current[id];
		if (!thread || thread.status === 'error') void loadInitialMessages(id);
	}

	openConversationRef.current = (id) => openConversation(id);

	function backToList() {
		setMobileView('list');
		setMembersOpen(false);
	}

	function toggleMembers(open: boolean) {
		setMembersOpen(open);
		// Le focus suit le panneau (le bouton n'est visible que sur petit écran).
		requestAnimationFrame(() =>
			(open ? membersCloseRef.current : membersToggleRef.current)?.focus(),
		);
	}

	function handleCreated(conversation: Conversation) {
		setCreationMode(null);
		socketRef.current?.send({ type: 'conversation:subscribe', conversation_id: conversation.id });
		setConversations((list) =>
			sortConversations([conversation, ...list.filter((c) => c.id !== conversation.id)]),
		);
		conversationIdsRef.current.add(conversation.id);
		openConversation(conversation.id);
	}

	// --- Gestion du groupe ouvert ----------------------------------------------

	/**
	 * Exécute une action de groupe. Renvoie un message d'erreur, ou null en cas
	 * de succès. `drop` : la conversation disparaît ensuite de mon écran.
	 */
	async function runGroupAction(
		action: (id: string) => Promise<void>,
		after: { drop: string } | 'refresh',
	): Promise<string | null> {
		if (!active) return 'Aucune conversation ouverte.';
		const id = active.id;
		try {
			await action(id);
		} catch (error) {
			if (isUnauthorized(error)) return null;
			return describeGroupError(error);
		}
		if (after === 'refresh') {
			try {
				// Le serveur envoie aussi conversation:updated ; on relit pour ne rien dépendre du socket.
				upsertConversation(await getConversation(id));
			} catch (error) {
				isUnauthorized(error);
			}
		} else {
			dropConversation(id, after.drop);
		}
		return null;
	}

	const groupActions: GroupActions = {
		rename: (name) => runGroupAction((id) => renameGroup(id, name), 'refresh'),
		addMember: (userId) => runGroupAction((id) => addParticipant(id, userId), 'refresh'),
		removeMember: (userId) => runGroupAction((id) => removeParticipant(id, userId), 'refresh'),
		changeRole: (userId, role) =>
			runGroupAction((id) => changeParticipantRole(id, userId, role), 'refresh'),
		leave: () => runGroupAction((id) => leaveGroup(id), { drop: 'Vous avez quitté le groupe.' }),
		deleteGroup: () => runGroupAction((id) => deleteGroup(id), { drop: 'Le groupe a été supprimé.' }),
	};

	// --- Envoi --------------------------------------------------------------

	async function handleSubmit(event: TargetedSubmitEvent<HTMLFormElement>) {
		event.preventDefault();
		const content = draft.trim();
		if (!content || !active || isSending) return;
		setErrorMessage('');
		const clientMessageId = crypto.randomUUID();
		const now = new Date().toISOString();
		const pendingMessage: Message = {
			id: `pending:${clientMessageId}`,
			conversation_id: active.id,
			sender_id: userRef.current?.id ?? null,
			content,
			client_message_id: clientMessageId,
			created_at: now,
			updated_at: now,
		};
		pendingScrollRef.current = { kind: 'bottom' };
		stickToBottomRef.current = true;
		setPendingMessages((pending) => [...pending, pendingMessage]);

		// Voie normale : WebSocket. Le message revient par message:new.
		if (socketRef.current?.send({
			type: 'message:send',
			conversation_id: active.id,
			content,
			client_message_id: clientMessageId,
		})) {
			setDraft('');
			stickToBottomRef.current = true;
			return;
		}

		// WebSocket coupé : envoi par l'API REST.
		setIsSending(true);
		try {
			const message = await sendMessageRest(active.id, content, clientMessageId);
			setDraft('');
			handleIncomingMessage(message);
		} catch (error) {
			if (isUnauthorized(error)) return;
			setErrorMessage(
				error instanceof ApiError
					? `Message non envoyé : ${error.message}`
					: 'Message non envoyé : serveur injoignable.',
			);
			setPendingMessages((pending) =>
				pending.filter((item) => item.client_message_id !== clientMessageId),
			);
		} finally {
			setIsSending(false);
		}
	}

	// --- Rendu --------------------------------------------------------------

	const myId = user?.id;
	const pendingForActive = pendingMessages.filter((message) => message.conversation_id === activeId);
	const messages = mergeMessages(activeThread?.messages ?? [], pendingForActive);
	const pendingMessageIds = new Set(pendingForActive.map((message) => message.id));

	const lastMineMessage = [...messages].reverse().find((message) => message.sender_id === myId);
	const lastMineStatus = lastMineMessage
		? resolveMessageStatus(lastMineMessage, myId, activeId ? receiptMarkers[activeId] : undefined)
		: null;
	const visibleLastMineStatus =
		lastMineStatus === 'READ' && !settings.showSeen ? 'DELIVERED' : lastMineStatus;

	return (
		<div class="chat">
			<Header
				user={user}
				connectionStatus={socketStatus}
				onUserUpdated={handleProfileUpdated}
				onUnauthorized={isUnauthorized}
			/>

			<div
				class={`chat-body ${mobileView === 'list' ? 'is-list' : 'is-conversation'}${membersOpen ? ' is-members-open' : ''}`}
			>
				<aside class="chat-sidebar">
					<h2>Conversations</h2>
					{notice && (
						<p class="chat-notice" role="status">
							{notice}
						</p>
					)}

					{creationMode ? (
						<NewConversationForm
							mode={creationMode}
							onCreated={handleCreated}
							onCancel={() => setCreationMode(null)}
							onUnauthorized={isUnauthorized}
						/>
					) : (
						<div class="chat-new-choices">
							<button type="button" class="chat-new-toggle" onClick={() => setCreationMode('direct')}>
								+ Message privé
							</button>
							<button
								type="button"
								class="chat-new-toggle is-secondary"
								onClick={() => setCreationMode('group')}
							>
								+ Nouveau groupe
							</button>
						</div>
					)}

					<ul>
						{listStatus === 'loading' && <li class="chat-empty">Chargement…</li>}
						{listStatus === 'error' && (
							<li class="chat-empty">
								Impossible de charger les conversations.{' '}
								<button type="button" class="chat-link" onClick={() => void refreshConversations()}>
									Réessayer
								</button>
							</li>
						)}
						{listStatus === 'loaded' && conversations.length === 0 && (
							<li class="chat-empty">Aucune conversation.</li>
						)}
						{conversations.map((c) => (
							<li key={c.id}>
								<button
									type="button"
									class={c.id === activeId ? 'chat-conversation is-active' : 'chat-conversation'}
									ref={c.id === activeId ? activeConversationRef : undefined}
									aria-current={c.id === activeId ? 'true' : undefined}
									onClick={() => openConversation(c.id)}
								>
									<KindBadge kind={c.kind} />
									<span class="chat-conversation-name">{conversationTitle(c, myId)}</span>
									{(unread[c.id] ?? 0) > 0 && (
										<span class="chat-unread" aria-label={`${unread[c.id]} non lu(s)`}>
											{unread[c.id]}
										</span>
									)}
								</button>
							</li>
						))}
					</ul>
				</aside>

				<section class="chat-main">
					<button
						type="button"
						class="chat-back"
						ref={backButtonRef}
						aria-label="Retour aux conversations"
						onClick={backToList}
					>
						<svg aria-hidden="true" viewBox="0 0 24 24" width="22" height="22">
							<path d="M15 5l-7 7 7 7" fill="none" stroke="currentColor" stroke-width="2.5" stroke-linecap="round" stroke-linejoin="round" />
						</svg>
					</button>
					<h2>
						{active && <KindBadge kind={active.kind} />}
						<span class="chat-title-text">{active ? conversationTitle(active, myId) : 'ChatISEN'}</span>
					</h2>
					<CallButtons
						disabled={!active || !callTarget || callBusy}
						disabledReason={
							active && !callTarget ? 'Les appels ne sont possibles que dans une conversation privée à deux.' : undefined
						}
						onAudio={() => active && callTarget && void call.start(active.id, callTarget, 'voice')}
						onVideo={() => active && callTarget && void call.start(active.id, callTarget, 'video')}
					/>
					<button
						type="button"
						class="chat-members-toggle"
						ref={membersToggleRef}
						aria-label="Afficher les membres"
						aria-expanded={membersOpen}
						onClick={() => toggleMembers(!membersOpen)}
					>
						<svg aria-hidden="true" viewBox="0 0 24 24" width="22" height="22">
							<circle cx="9" cy="8" r="3.5" fill="currentColor" />
							<path d="M2 20a7 7 0 0 1 14 0z" fill="currentColor" />
							<circle cx="17" cy="9" r="2.8" fill="currentColor" opacity="0.7" />
							<path d="M15.5 14.2A6 6 0 0 1 22 20h-4.5a8.5 8.5 0 0 0-2-5.8z" fill="currentColor" opacity="0.7" />
						</svg>
					</button>

					<ul class="chat-messages" ref={messagesRef} onScroll={handleScroll} aria-live="polite">
						{!active && <li class="chat-empty">Choisissez ou créez une conversation.</li>}
						{active && activeThread?.status === 'loading' && <li class="chat-empty">Chargement…</li>}
						{active && activeThread?.status === 'error' && (
							<li class="chat-empty">
								Impossible de charger les messages.{' '}
								<button type="button" class="chat-link" onClick={() => void loadInitialMessages(active.id)}>
									Réessayer
								</button>
							</li>
						)}
						{active && activeThread?.status === 'loaded' && activeThread.hasMore && (
							<li class="chat-older">
								<button
									type="button"
									class="chat-link"
									onClick={() => void loadOlderMessages()}
									disabled={activeThread.loadingOlder}
								>
									{activeThread.loadingOlder ? 'Chargement…' : 'Messages précédents'}
								</button>
							</li>
						)}
						{active && activeThread?.status === 'loaded' && messages.length === 0 && (
							<li class="chat-empty">Aucun message pour l'instant.</li>
						)}
						{messages.map((m) => {
							const isMine = m.sender_id === myId;
							const isPending = pendingMessageIds.has(m.id);
							return (
								<li
									key={m.id}
									class={`chat-message${isMine ? ' is-mine' : ''}${isPending ? ' is-pending' : ''}`}
								>
									{active?.kind === 'group' && <span class="chat-message-author">{senderLabel(m, active)}</span>}
									<p>{m.content}</p>
									<span class="chat-message-time">
										<time dateTime={m.created_at}>{formatTime(m.created_at)}</time>
										{isPending && (
											<svg
												class="chat-message-pending-icon"
												viewBox="0 0 16 16"
												role="img"
												aria-label="En attente d'envoi"
											>
												<circle cx="8" cy="8" r="6" />
												<path d="M8 4.5v3.8l2.4 1.4" />
											</svg>
										)}
										{!isPending && isMine && m.id === lastMineMessage?.id && visibleLastMineStatus && (
											<span class="chat-message-state" aria-label={`État du message : ${visibleLastMineStatus}`}>
												{' · '}
												{visibleLastMineStatus === 'READ'
													? 'Lu'
													: visibleLastMineStatus === 'DELIVERED'
														? 'Distribué'
														: 'Envoyé'}
											</span>
										)}
									</span>
								</li>
							);
						})}
					</ul>

					{errorMessage && (
						<p class="chat-error" role="alert">
							{errorMessage}
						</p>
					)}

					<form class="chat-input" onSubmit={handleSubmit}>
						<label for="chat-message-input" class="chat-visually-hidden">Message</label>
						<input
							type="text"
							id="chat-message-input"
							placeholder="Écrire un message…"
							maxLength={MESSAGE_MAX}
							value={draft}
							disabled={!active}
							onInput={(e) => setDraft(e.currentTarget.value)}
						/>
						<button type="submit" disabled={!active || !draft.trim() || isSending}>
							Envoyer
						</button>
					</form>
				</section>

				<MembersPanel
					key={active?.id ?? 'none'}
					conversation={active}
					title={active ? conversationTitle(active, myId) : ''}
					actions={groupActions}
					onUnauthorized={isUnauthorized}
					me={user}
					myStatus={socketStatus}
					presence={presence}
					onClose={() => toggleMembers(false)}
					closeButtonRef={membersCloseRef}
				/>
			</div>

			<CallLayer
				call={call}
				nameOf={participantLabel}
				titleOf={titleOfConversation}
				isGroup={(id) => conversationsRef.current.find((c) => c.id === id)?.kind === 'group'}
			/>
		</div>
	);
}
