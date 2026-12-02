import type { TargetedSubmitEvent } from 'preact';
import { useEffect, useRef, useState } from 'preact/hooks';
import './Chat.css';
import { Header } from '../../components/Header';

interface Message {
	id: number;
	author: string;
	content: string;
	time: string;
}

interface Conversation {
	id: number;
	name: string;
	messages: Message[];
}

// Données de démonstration, en attendant l'API et le WebSocket.
const CURRENT_USER = 'Moi';

const DEMO_CONVERSATIONS: Conversation[] = [
	{
		id: 1,
		name: 'Général',
		messages: [
			{ id: 1, author: 'Alice', content: 'Salut tout le monde !', time: '09:12' },
			{ id: 2, author: CURRENT_USER, content: 'Hello Alice, ça va ?', time: '09:13' },
			{ id: 3, author: 'Alice', content: 'Très bien, on avance sur le projet DevOps.', time: '09:14' },
		],
	},
	{
		id: 2,
		name: 'Projet DevOps',
		messages: [
			{ id: 1, author: 'Bob', content: 'La CI passe enfin au vert.', time: '10:02' },
		],
	},
	{
		id: 3,
		name: 'Bob',
		messages: [],
	},
];

function currentTime() {
	return new Date().toLocaleTimeString('fr-FR', { hour: '2-digit', minute: '2-digit' });
}

export function Chat() {
	const [conversations, setConversations] = useState(DEMO_CONVERSATIONS);
	const [activeId, setActiveId] = useState(DEMO_CONVERSATIONS[0].id);
	const [draft, setDraft] = useState('');
	// Sur mobile, une seule colonne est visible : la liste ou la conversation.
	// Sur bureau, cette valeur n'a aucun effet (les deux colonnes restent affichées).
	const [mobileView, setMobileView] = useState<'list' | 'conversation'>('list');
	const backButtonRef = useRef<HTMLButtonElement>(null);
	const activeConversationRef = useRef<HTMLButtonElement>(null);

	const active = conversations.find((c) => c.id === activeId) ?? conversations[0];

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

	function openConversation(id: number) {
		setActiveId(id);
		setMobileView('conversation');
	}

	function backToList() {
		setMobileView('list');
	}

	function handleSubmit(event: TargetedSubmitEvent<HTMLFormElement>) {
		event.preventDefault();
		const content = draft.trim();
		if (!content) return;

		setConversations((list) =>
			list.map((c) =>
				c.id === active.id
					? {
						...c,
						messages: [
							...c.messages,
							{ id: c.messages.length + 1, author: CURRENT_USER, content, time: currentTime() },
						],
					}
					: c,
			),
		);
		setDraft('');
	}

	return (
		<div class="chat">
			<Header />

			<div class={mobileView === 'list' ? 'chat-body is-list' : 'chat-body is-conversation'}>
				<aside class="chat-sidebar">
					<h2>Conversations</h2>
					<ul>
						{conversations.map((c) => (
							<li key={c.id}>
								<button
									type="button"
									class={c.id === active.id ? 'chat-conversation is-active' : 'chat-conversation'}
									ref={c.id === active.id ? activeConversationRef : undefined}
									aria-current={c.id === active.id ? 'true' : undefined}
									onClick={() => openConversation(c.id)}
								>
									{c.name}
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
					<h2>{active.name}</h2>

					<ul class="chat-messages">
						{active.messages.length === 0 && (
							<li class="chat-empty">Aucun message pour l'instant.</li>
						)}
						{active.messages.map((m) => (
							<li
								key={m.id}
								class={m.author === CURRENT_USER ? 'chat-message is-mine' : 'chat-message'}
							>
								<span class="chat-message-author">{m.author}</span>
								<p>{m.content}</p>
								<span class="chat-message-time">{m.time}</span>
							</li>
						))}
					</ul>

					<form class="chat-input" onSubmit={handleSubmit}>
						<label for="chat-message-input" class="chat-visually-hidden">Message</label>
						<input
							type="text"
							id="chat-message-input"
							placeholder="Écrire un message…"
							value={draft}
							onInput={(e) => setDraft(e.currentTarget.value)}
						/>
						<button type="submit" disabled={!draft.trim()}>Envoyer</button>
					</form>
				</section>
			</div>
		</div>
	);
}
