import type { Ref } from 'preact';
import type { Conversation, Participant, User } from '../../api/client';
import type { SocketStatus } from '../../api/socket';

/** Statut de présence connu pour chaque utilisateur (null : le serveur n'en envoie pas). */
export type PresenceMap = Record<string, 'online' | 'offline'> | null;

type MemberStatus = 'online' | 'offline' | 'unknown';

interface Props {
	conversation: Conversation | null;
	me: User | null;
	myStatus: SocketStatus;
	presence: PresenceMap;
	onClose: () => void;
	closeButtonRef: Ref<HTMLButtonElement>;
}

export function participantName(p: Participant): string {
	return p.display_name || p.username;
}

/**
 * Troisième colonne de la page de chat, à la manière de Discord : membres de la
 * conversation ouverte, regroupés selon qu'ils sont en ligne ou non.
 *
 * Les participants viennent du champ `participants` des conversations et la
 * présence des trames WebSocket `presence:*`. Tant que le backend ne les
 * fournit pas, le panneau affiche ce qu'il sait (l'utilisateur courant) et le dit.
 */
export function MembersPanel({ conversation, me, myStatus, presence, onClose, closeButtonRef }: Props) {
	const participants = conversation?.participants;

	function statusOf(userId: string): MemberStatus {
		if (userId === me?.id) return myStatus === 'open' ? 'online' : 'offline';
		if (!presence) return 'unknown';
		return presence[userId] ?? 'offline';
	}

	// Sans liste de participants, on ne connaît que soi-même.
	const members: Participant[] =
		participants ??
		(me && conversation
			? [{ user_id: me.id, username: me.username, display_name: me.display_name, role: conversation.role }]
			: []);

	const byName = (a: Participant, b: Participant) =>
		participantName(a).localeCompare(participantName(b), 'fr', { sensitivity: 'base' });
	const online = members.filter((m) => statusOf(m.user_id) === 'online').sort(byName);
	const offline = members.filter((m) => statusOf(m.user_id) === 'offline').sort(byName);
	const unknown = members.filter((m) => statusOf(m.user_id) === 'unknown').sort(byName);

	function renderMember(m: Participant) {
		const status = statusOf(m.user_id);
		const name = participantName(m);
		const isMe = m.user_id === me?.id;
		const statusText =
			status === 'online' ? 'en ligne' : status === 'offline' ? 'hors ligne' : 'statut inconnu';
		return (
			<li key={m.user_id} class={`chat-member is-${status}`}>
				<span class="chat-member-avatar" aria-hidden="true">
					{name.trim().charAt(0).toUpperCase()}
					<span class={`chat-member-dot is-${status}`} />
				</span>
				<span class="chat-member-name">
					{name}
					{isMe && <span class="chat-member-me"> (vous)</span>}
					<span class="chat-visually-hidden">, {statusText}</span>
				</span>
				{conversation?.kind === 'group' && m.role === 'admin' && (
					<span class="chat-member-role">Admin</span>
				)}
			</li>
		);
	}

	function renderGroup(title: string, list: Participant[]) {
		if (list.length === 0) return null;
		return (
			<section class="chat-members-group" aria-label={`${title} : ${list.length}`}>
				<h3>
					{title} — {list.length}
				</h3>
				<ul>{list.map(renderMember)}</ul>
			</section>
		);
	}

	return (
		<aside class="chat-members" aria-label="Membres de la conversation">
			<h2>
				Membres
				<button
					type="button"
					class="chat-members-close"
					ref={closeButtonRef}
					aria-label="Fermer la liste des membres"
					onClick={onClose}
				>
					<svg aria-hidden="true" viewBox="0 0 24 24" width="20" height="20">
						<path d="M6 6l12 12M18 6L6 18" fill="none" stroke="currentColor" stroke-width="2.5" stroke-linecap="round" />
					</svg>
				</button>
			</h2>

			<div class="chat-members-body">
				{!conversation && <p class="chat-empty">Aucune conversation ouverte.</p>}
				{conversation && (
					<>
						{renderGroup('En ligne', online)}
						{renderGroup('Hors ligne', offline)}
						{renderGroup('Membres', unknown)}
						{!participants && (
							<p class="chat-members-note">
								La liste des autres membres n'est pas encore fournie par le serveur.
							</p>
						)}
						{participants && !presence && unknown.length > 0 && (
							<p class="chat-members-note">
								Le serveur n'indique pas encore qui est en ligne.
							</p>
						)}
					</>
				)}
			</div>
		</aside>
	);
}
