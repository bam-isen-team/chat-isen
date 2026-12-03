import type { TargetedSubmitEvent } from 'preact';
import { useState } from 'preact/hooks';
import {
	ApiError,
	type Conversation,
	createDirectConversation,
	createGroupConversation,
} from '../../api/client';

const UUID_PATTERN = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;

interface Props {
	currentUserId: string | null;
	onCreated: (conversation: Conversation) => void;
	onCancel: () => void;
	onUnauthorized: (error: unknown) => boolean;
}

/**
 * Création d'une conversation. Le backend n'a pas (encore) de recherche
 * d'utilisateurs : on saisit l'identifiant (UUID) des participants, visible
 * dans le menu profil de chacun.
 * - un identifiant sans nom → conversation directe (POST /conversations/direct)
 * - sinon → groupe (POST /conversations/groups)
 */
export function NewConversationForm({ currentUserId, onCreated, onCancel, onUnauthorized }: Props) {
	const [ids, setIds] = useState('');
	const [name, setName] = useState('');
	const [error, setError] = useState('');
	const [isSubmitting, setIsSubmitting] = useState(false);

	async function handleSubmit(event: TargetedSubmitEvent<HTMLFormElement>) {
		event.preventDefault();
		const participantIds = [...new Set(ids.split(/[\s,;]+/).filter(Boolean))];
		const groupName = name.trim();

		if (participantIds.length === 0) {
			setError('Indiquez au moins un identifiant.');
			return;
		}
		const invalid = participantIds.find((id) => !UUID_PATTERN.test(id));
		if (invalid) {
			setError(`Identifiant invalide : ${invalid}`);
			return;
		}
		if (participantIds.includes(currentUserId ?? '')) {
			setError('Inutile d’ajouter votre propre identifiant.');
			return;
		}

		setError('');
		setIsSubmitting(true);
		try {
			const conversation =
				participantIds.length === 1 && !groupName
					? await createDirectConversation(participantIds[0])
					: await createGroupConversation(groupName || null, participantIds);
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
			<label for="chat-new-ids">Identifiant(s) des participants</label>
			<input
				id="chat-new-ids"
				type="text"
				placeholder="UUID, séparés par des virgules"
				value={ids}
				onInput={(e) => setIds(e.currentTarget.value)}
				autoComplete="off"
				required
			/>
			<label for="chat-new-name">Nom du groupe (facultatif)</label>
			<input
				id="chat-new-name"
				type="text"
				maxLength={100}
				value={name}
				onInput={(e) => setName(e.currentTarget.value)}
				autoComplete="off"
			/>
			{error && (
				<p class="chat-new-error" role="alert">
					{error}
				</p>
			)}
			<div class="chat-new-actions">
				<button type="button" class="is-secondary" onClick={onCancel}>
					Annuler
				</button>
				<button type="submit" disabled={isSubmitting}>
					{isSubmitting ? 'Création…' : 'Créer'}
				</button>
			</div>
		</form>
	);
}
