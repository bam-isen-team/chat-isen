import type { TargetedSubmitEvent } from 'preact';
import { useEffect, useState } from 'preact/hooks';
import {
	ApiError,
	type Conversation,
	createDirectConversation,
	createGroupConversation,
	searchUsers,
	type UserSearchResult,
} from '../../api/client';

const SEARCH_DELAY_MS = 250;
const SEARCH_MAX_LENGTH = 50; // limite du backend sur « q »
const GROUP_NAME_MAX = 100; // limite du backend

interface Props {
	mode: 'direct' | 'group';
	onCreated: (conversation: Conversation) => void;
	onCancel: () => void;
	onUnauthorized: (error: unknown) => boolean;
}

function label(user: UserSearchResult): string {
	return user.display_name || user.username;
}

/**
 * Création d'une conversation : le mode est choisi explicitement entre un
 * message privé (un destinataire) et un groupe nommé (plusieurs membres).
 */
export function NewConversationForm({ mode, onCreated, onCancel, onUnauthorized }: Props) {
	const [query, setQuery] = useState('');
	const [results, setResults] = useState<UserSearchResult[]>([]);
	const [searchState, setSearchState] = useState<'idle' | 'loading' | 'done' | 'error' | 'unavailable'>('idle');
	const [selected, setSelected] = useState<UserSearchResult[]>([]);
	const [name, setName] = useState('');
	const [error, setError] = useState('');
	const [isSubmitting, setIsSubmitting] = useState(false);

	// Recherche avec un court délai, et annulation de la requête précédente.
	useEffect(() => {
		const text = query.trim();
		if (!text) {
			setResults([]);
			setSearchState('idle');
			return;
		}
		setSearchState('loading');
		const controller = new AbortController();
		const timer = setTimeout(async () => {
			try {
				const found = await searchUsers(text, controller.signal);
				setResults(found);
				setSearchState('done');
			} catch (err) {
				if (controller.signal.aborted) return;
				if (onUnauthorized(err)) return;
				// Route absente : backend pas encore mis à jour.
				setSearchState(err instanceof ApiError && err.status === 404 ? 'unavailable' : 'error');
			}
		}, SEARCH_DELAY_MS);
		return () => {
			clearTimeout(timer);
			controller.abort();
		};
		// eslint-disable-next-line react-hooks/exhaustive-deps
	}, [query]);

	const selectedIds = new Set(selected.map((u) => u.id));
	const suggestions = results.filter((u) => !selectedIds.has(u.id));
	const isGroup = mode === 'group';

	function select(user: UserSearchResult) {
		setSelected((list) => (mode === 'direct' ? [user] : [...list, user]));
		if (mode === 'group') setQuery('');
		setError('');
	}

	function unselect(id: string) {
		setSelected((list) => list.filter((u) => u.id !== id));
	}

	async function handleSubmit(event: TargetedSubmitEvent<HTMLFormElement>) {
		event.preventDefault();
		if (selected.length === 0) {
			setError(mode === 'group' ? 'Choisissez au moins une personne.' : 'Choisissez un utilisateur.');
			return;
		}
		if (mode === 'group' && !name.trim()) {
			setError('Saisissez un nom pour le groupe.');
			return;
		}
		setError('');
		setIsSubmitting(true);
		try {
			const conversation =
				mode === 'group'
					? await createGroupConversation(name.trim(), selected.map((u) => u.id))
					: await createDirectConversation(selected[0].id);
			onCreated(conversation);
		} catch (err) {
			if (onUnauthorized(err)) return;
			setError(
				err instanceof ApiError
					? `Création impossible : ${err.message}`
					: 'Création impossible : serveur injoignable.',
			);
		} finally {
			setIsSubmitting(false);
		}
	}

	return (
		<form class="chat-new" onSubmit={handleSubmit}>
			<h3>{isGroup ? 'Nouveau groupe' : 'Message privé'}</h3>
			{isGroup && (
				<>
					<label for="chat-new-name">Nom du groupe</label>
					<input
						id="chat-new-name"
						type="text"
						placeholder="Nom du groupe"
						maxLength={GROUP_NAME_MAX}
						value={name}
						onInput={(e) => setName(e.currentTarget.value)}
						autoComplete="off"
						required
					/>
				</>
			)}
			<label for="chat-new-search">
				{isGroup ? 'Ajouter des membres' : 'Rechercher un utilisateur'}
			</label>
			<input
				id="chat-new-search"
				type="search"
				placeholder="Nom d'utilisateur"
				value={query}
				maxLength={SEARCH_MAX_LENGTH}
				onInput={(e) => setQuery(e.currentTarget.value)}
				autoComplete="off"
				disabled={mode === 'direct' && selected.length > 0}
			/>

			{selected.length > 0 && (
				<ul class="chat-new-selected" aria-label="Personnes choisies">
					{selected.map((u) => (
						<li key={u.id}>
							<span>{label(u)}</span>
							<button
								type="button"
								aria-label={`Retirer ${label(u)}`}
								onClick={() => unselect(u.id)}
							>
								×
							</button>
						</li>
					))}
				</ul>
			)}

			<div class="chat-new-results" role="status">
				{searchState === 'loading' && <p class="chat-new-hint">Recherche…</p>}
				{searchState === 'unavailable' && (
					<p class="chat-new-error">
						La recherche d'utilisateurs n'est pas disponible sur ce serveur.
					</p>
				)}
				{searchState === 'error' && (
					<p class="chat-new-error">La recherche a échoué, réessayez.</p>
				)}
				{searchState === 'done' && suggestions.length === 0 && (
					<p class="chat-new-hint">Aucun utilisateur trouvé.</p>
				)}
			</div>
			{suggestions.length > 0 &&
				!(mode === 'direct' && selected.length > 0) &&
				searchState !== 'error' &&
				searchState !== 'unavailable' && (
				<ul class="chat-new-suggestions" aria-label="Résultats de la recherche">
					{suggestions.map((u) => (
						<li key={u.id}>
							<button type="button" onClick={() => select(u)}>
								<span class="chat-new-suggestion-name">{label(u)}</span>
								{u.display_name && u.display_name !== u.username && (
									<span class="chat-new-suggestion-username">@{u.username}</span>
								)}
							</button>
						</li>
					))}
				</ul>
			)}

			{selected.length > 0 && (
				<p class="chat-new-hint">
					{isGroup
						? `${selected.length} membre${selected.length > 1 ? 's' : ''} sélectionné${selected.length > 1 ? 's' : ''}.`
						: 'Une conversation privée sera créée avec cet utilisateur.'}
				</p>
			)}

			{error && (
				<p class="chat-new-error" role="alert">
					{error}
				</p>
			)}
			<div class="chat-new-actions">
				<button type="button" class="is-secondary" onClick={onCancel}>
					Annuler
				</button>
				<button type="submit" disabled={isSubmitting || selected.length === 0}>
					{isSubmitting ? 'Création…' : isGroup ? 'Créer le groupe' : 'Créer la conversation'}
				</button>
			</div>
		</form>
	);
}
