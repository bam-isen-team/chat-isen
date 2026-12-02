import type { TargetedSubmitEvent } from 'preact';
import { useState } from 'preact/hooks';
import './Chat.css';
import Logo from '../../assets/chat-isen-logo.png';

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

	const active = conversations.find((c) => c.id === activeId) ?? conversations[0];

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
			<header class="chat-header">
				<img src={Logo} alt="ChatISEN logo" height="50" width="50" />
				<span class="chat-header-title">ChatISEN</span>
			</header>

			<div class="chat-body">
				<aside class="chat-sidebar">
					<h2>Conversations</h2>
					<ul>
						{conversations.map((c) => (
							<li key={c.id}>
								<button
									type="button"
									class={c.id === active.id ? 'chat-conversation is-active' : 'chat-conversation'}
									onClick={() => setActiveId(c.id)}
								>
									{c.name}
								</button>
							</li>
						))}
					</ul>
				</aside>

				<section class="chat-main">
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
