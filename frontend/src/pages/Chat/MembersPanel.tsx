import type { Ref } from 'preact';
import { useEffect, useState } from 'preact/hooks';
import { searchUsers, type Conversation, type Participant, type User, type UserSearchResult } from '../../api/client';
import type { SocketStatus } from '../../api/socket';

/** Statut de présence connu pour chaque utilisateur (null : pas encore reçu du serveur). */
export type PresenceMap = Record<string, 'online' | 'offline'> | null;

type MemberStatus = 'online' | 'offline' | 'unknown';

/** Actions de gestion du groupe ; chacune renvoie un message d'erreur, ou null en cas de succès. */
export interface GroupActions {
	rename: (name: string | null) => Promise<string | null>;
	addMember: (userId: string) => Promise<string | null>;
	removeMember: (userId: string) => Promise<string | null>;
	changeRole: (userId: string, role: 'admin' | 'member') => Promise<string | null>;
	leave: () => Promise<string | null>;
	deleteGroup: () => Promise<string | null>;
}

type Pending =
	| { kind: 'remove'; member: Participant }
	| { kind: 'role'; member: Participant; role: 'admin' | 'member' }
	| { kind: 'leave' }
	| { kind: 'delete' };

interface Props {
	conversation: Conversation | null;
	/** Titre affiché de la conversation (nom du groupe). */
	title: string;
	me: User | null;
	myStatus: SocketStatus;
	presence: PresenceMap;
	actions: GroupActions;
	onUnauthorized: (error: unknown) => boolean;
	onClose: () => void;
	closeButtonRef: Ref<HTMLButtonElement>;
}

const GROUP_NAME_MAX = 100; // limite du backend

export function participantName(p: Participant): string {
	return p.display_name || p.username;
}

/**
 * Troisième colonne de la page de chat, à la manière de Discord : membres de la
 * conversation ouverte, regroupés selon qu'ils sont en ligne ou non.
 *
 * Les participants viennent du champ `participants` des conversations (mis à jour
 * en direct par conversation:updated) et la présence des trames `presence:*`.
 * Dans un groupe, les admins peuvent renommer, retirer un membre, changer un rôle
 * ou supprimer le groupe ; tout membre peut le quitter. Chaque action demande
 * une confirmation.
 */
export function MembersPanel({
	conversation,
	title,
	me,
	myStatus,
	presence,
	actions,
	onUnauthorized,
	onClose,
	closeButtonRef,
}: Props) {
	const [menuFor, setMenuFor] = useState<string | null>(null);
	const [pending, setPending] = useState<Pending | null>(null);
	const [isRenaming, setIsRenaming] = useState(false);
	const [nameDraft, setNameDraft] = useState('');
	const [busy, setBusy] = useState(false);
	const [actionError, setActionError] = useState('');
	const [isAddingMembers, setIsAddingMembers] = useState(false);
	const [addQuery, setAddQuery] = useState('');
	const [addResults, setAddResults] = useState<UserSearchResult[]>([]);
	const [addSearchState, setAddSearchState] = useState<'idle' | 'loading' | 'done' | 'error'>('idle');

	const participants = conversation?.participants;
	const isGroup = conversation?.kind === 'group';
	const isAdmin = isGroup && conversation?.role === 'admin';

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

	const adminCount = members.filter((m) => m.role === 'admin').length;
	const isOnlyAdmin = isAdmin && adminCount <= 1;
	const isOnlyMember = members.length <= 1;
	/** Le backend refuse qu'un dernier admin parte tant qu'il reste d'autres membres. */
	const mustPromoteBeforeLeaving = isOnlyAdmin && !isOnlyMember;
	const memberIds = new Set(members.map((member) => member.user_id));
	const addSuggestions = addResults.filter((user) => !memberIds.has(user.id));

	useEffect(() => {
		const query = addQuery.trim();
		if (!isAddingMembers || !isAdmin || !query) {
			setAddResults([]);
			setAddSearchState('idle');
			return;
		}
		const controller = new AbortController();
		setAddSearchState('loading');
		const timer = setTimeout(async () => {
			try {
				setAddResults(await searchUsers(query, controller.signal));
				setAddSearchState('done');
			} catch (error) {
				if (controller.signal.aborted) return;
				if (onUnauthorized(error)) return;
				setAddSearchState('error');
			}
		}, 250);
		return () => {
			clearTimeout(timer);
			controller.abort();
		};
	}, [addQuery, isAddingMembers, isAdmin, onUnauthorized]);

	async function run(action: () => Promise<string | null>, onDone?: () => void) {
		setBusy(true);
		setActionError('');
		const error = await action();
		setBusy(false);
		if (error) {
			setActionError(error);
			return;
		}
		onDone?.();
	}

	function confirmPending() {
		if (!pending) return;
		const current = pending;
		const call =
			current.kind === 'remove'
				? () => actions.removeMember(current.member.user_id)
				: current.kind === 'role'
					? () => actions.changeRole(current.member.user_id, current.role)
					: current.kind === 'leave'
						? () => actions.leave()
						: () => actions.deleteGroup();
		void run(call, () => setPending(null));
	}

	function askConfirmation(next: Pending) {
		setActionError('');
		setIsRenaming(false);
		setMenuFor(null);
		setPending(next);
	}

	function startRename() {
		setActionError('');
		setPending(null);
		setNameDraft(conversation?.name ?? '');
		setIsRenaming(true);
	}

	function addMember(user: UserSearchResult) {
		setActionError('');
		void run(() => actions.addMember(user.id), () => setAddQuery(''));
	}

	function submitRename(event: Event) {
		event.preventDefault();
		void run(
			() => actions.rename(nameDraft.trim() || null),
			() => setIsRenaming(false),
		);
	}

	function confirmationText(p: Pending): string {
		switch (p.kind) {
			case 'remove':
				return `Retirer ${participantName(p.member)} du groupe ?`;
			case 'role':
				return p.role === 'admin'
					? `Nommer ${participantName(p.member)} administrateur du groupe ?`
					: `Retirer les droits d'administrateur à ${participantName(p.member)} ?`;
			case 'leave':
				return isOnlyMember
					? `Quitter « ${title} » ? Vous êtes le dernier membre : le groupe sera supprimé.`
					: `Quitter le groupe « ${title} » ? Vous ne verrez plus ses messages.`;
			case 'delete':
				return `Supprimer « ${title} » pour tous ses membres, avec tous ses messages ? Cette action est irréversible.`;
		}
	}

	function renderMember(m: Participant) {
		const status = statusOf(m.user_id);
		const name = participantName(m);
		const isMe = m.user_id === me?.id;
		const statusText =
			status === 'online' ? 'en ligne' : status === 'offline' ? 'hors ligne' : 'statut inconnu';
		const canManage = isAdmin && !isMe;
		const isMenuOpen = menuFor === m.user_id;
		return (
			<li key={m.user_id} class={`chat-member-item is-${status}`}>
				<div class="chat-member">
					<span class="chat-member-avatar" aria-hidden="true">
						{name.trim().charAt(0).toUpperCase()}
						<span class={`chat-member-dot is-${status}`} />
					</span>
					<span class="chat-member-name">
						{name}
						{isMe && <span class="chat-member-me"> (vous)</span>}
						<span class="chat-visually-hidden">, {statusText}</span>
					</span>
					{isGroup && m.role === 'admin' && <span class="chat-member-role">Admin</span>}
					{canManage && (
						<button
							type="button"
							class="chat-member-menu-button"
							aria-label={`Actions pour ${name}`}
							aria-expanded={isMenuOpen}
							onClick={() => setMenuFor(isMenuOpen ? null : m.user_id)}
						>
							<svg aria-hidden="true" viewBox="0 0 24 24" width="18" height="18">
								<circle cx="5" cy="12" r="2" fill="currentColor" />
								<circle cx="12" cy="12" r="2" fill="currentColor" />
								<circle cx="19" cy="12" r="2" fill="currentColor" />
							</svg>
						</button>
					)}
				</div>
				{canManage && isMenuOpen && (
					<div class="chat-member-menu">
						<button
							type="button"
							onClick={() =>
								askConfirmation({
									kind: 'role',
									member: m,
									role: m.role === 'admin' ? 'member' : 'admin',
								})
							}
						>
							{m.role === 'admin' ? 'Retirer admin' : 'Nommer admin'}
						</button>
						<button
							type="button"
							class="is-danger"
							onClick={() => askConfirmation({ kind: 'remove', member: m })}
						>
							Retirer du groupe
						</button>
					</div>
				)}
			</li>
		);
	}

	function renderGroup(label: string, list: Participant[]) {
		if (list.length === 0) return null;
		return (
			<section class="chat-members-group" aria-label={`${label} : ${list.length}`}>
				<h3>
					{label} — {list.length}
				</h3>
				<ul>{list.map(renderMember)}</ul>
			</section>
		);
	}

	function renderFooter() {
		if (!conversation || !isGroup) return null;

		if (pending) {
			const blocked = pending.kind === 'leave' && mustPromoteBeforeLeaving;
			return (
				<div class="chat-members-footer chat-members-confirm" role="alertdialog" aria-label="Confirmation">
					<p>
						{blocked
							? "Vous êtes le seul administrateur : nommez d'abord un autre administrateur avant de quitter le groupe."
							: confirmationText(pending)}
					</p>
					{actionError && (
						<p class="chat-members-error" role="alert">
							{actionError}
						</p>
					)}
					<div class="chat-members-confirm-actions">
						<button type="button" class="is-secondary" onClick={() => setPending(null)} disabled={busy}>
							{blocked ? 'Compris' : 'Annuler'}
						</button>
						{!blocked && (
							<button
								type="button"
								class={pending.kind === 'role' ? '' : 'is-danger'}
								onClick={confirmPending}
								disabled={busy}
							>
								{busy ? 'En cours…' : 'Confirmer'}
							</button>
						)}
					</div>
				</div>
			);
		}

		if (isRenaming) {
			return (
				<form class="chat-members-footer chat-members-rename" onSubmit={submitRename}>
					<label for="chat-group-name">Nom du groupe</label>
					<input
						id="chat-group-name"
						type="text"
						value={nameDraft}
						maxLength={GROUP_NAME_MAX}
						onInput={(e) => setNameDraft(e.currentTarget.value)}
						autoComplete="off"
					/>
					{actionError && (
						<p class="chat-members-error" role="alert">
							{actionError}
						</p>
					)}
					<div class="chat-members-confirm-actions">
						<button type="button" class="is-secondary" onClick={() => setIsRenaming(false)} disabled={busy}>
							Annuler
						</button>
						<button type="submit" disabled={busy}>
							{busy ? 'Enregistrement…' : 'Enregistrer'}
						</button>
					</div>
				</form>
			);
		}

		return (
			<div class="chat-members-footer">
				{actionError && (
					<p class="chat-members-error" role="alert">
						{actionError}
					</p>
				)}
				{isAdmin && (
					<>
						<button
							type="button"
							class="chat-members-action"
							aria-expanded={isAddingMembers}
							onClick={() => {
								setIsAddingMembers((open) => !open);
								setAddQuery('');
								setActionError('');
							}}
						>
							{isAddingMembers ? 'Fermer l’ajout de membres' : 'Ajouter des membres'}
						</button>
						{isAddingMembers && (
							<div class="chat-members-add">
								<label for="chat-add-member">Rechercher un utilisateur</label>
								<input
									id="chat-add-member"
									type="search"
									value={addQuery}
									maxLength={50}
									onInput={(event) => setAddQuery(event.currentTarget.value)}
									autoComplete="off"
								/>
								{addSearchState === 'loading' && <p>Recherche…</p>}
								{addSearchState === 'error' && (
									<p class="chat-members-error" role="alert">La recherche a échoué, réessayez.</p>
								)}
								{addSearchState === 'done' && addSuggestions.length === 0 && (
									<p>Aucun nouvel utilisateur trouvé.</p>
								)}
								<ul class="chat-members-add-results">
									{addSuggestions.map((user) => (
										<li key={user.id}>
											<button type="button" onClick={() => addMember(user)} disabled={busy}>
												<span>{user.display_name || user.username}</span>
												<span>@{user.username}</span>
											</button>
										</li>
									))}
								</ul>
							</div>
						)}
					</>
				)}
				{isAdmin && (
					<button type="button" class="chat-members-action" onClick={startRename}>
						Renommer le groupe
					</button>
				)}
				<button type="button" class="chat-members-action" onClick={() => askConfirmation({ kind: 'leave' })}>
					Quitter le groupe
				</button>
				{isAdmin && (
					<button
						type="button"
						class="chat-members-action is-danger"
						onClick={() => askConfirmation({ kind: 'delete' })}
					>
						Supprimer le groupe
					</button>
				)}
			</div>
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
								La liste des autres membres n'est pas disponible pour le moment.
							</p>
						)}
						{participants && !presence && unknown.length > 0 && (
							<p class="chat-members-note">Statuts de présence en cours de chargement…</p>
						)}
					</>
				)}
			</div>

			{renderFooter()}
		</aside>
	);
}
