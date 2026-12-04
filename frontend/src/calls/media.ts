import type { CallType } from './types';

/** Erreur d'accès au micro ou à la caméra, avec un message prêt à afficher. */
export class MediaAccessError extends Error {}

/**
 * Demande l'accès au micro (et à la caméra pour un appel vidéo).
 * Les erreurs du navigateur sont traduites en messages compréhensibles.
 */
export async function captureLocalMedia(type: CallType): Promise<MediaStream> {
	if (!window.isSecureContext) {
		throw new MediaAccessError(
			'Les appels nécessitent une connexion sécurisée (HTTPS) ou localhost : le navigateur bloque le micro et la caméra sinon.',
		);
	}
	if (!navigator.mediaDevices?.getUserMedia) {
		throw new MediaAccessError("Ce navigateur ne permet pas d'utiliser le micro ou la caméra.");
	}
	const wantsVideo = type === 'video';
	try {
		return await navigator.mediaDevices.getUserMedia({
			audio: true,
			video: wantsVideo ? { facingMode: 'user' } : false,
		});
	} catch (error) {
		throw new MediaAccessError(describeMediaError(error, wantsVideo));
	}
}

export function describeMediaError(error: unknown, wantsVideo: boolean): string {
	const name = error instanceof DOMException || error instanceof Error ? error.name : '';
	const devices = wantsVideo ? 'le micro et la caméra' : 'le micro';
	switch (name) {
		case 'NotAllowedError':
		case 'SecurityError':
			return `Accès refusé : autorisez ${devices} dans votre navigateur (icône à gauche de l'adresse), puis réessayez.`;
		case 'NotFoundError':
		case 'OverconstrainedError':
			return wantsVideo
				? 'Aucune caméra ou aucun micro détecté. Branchez-en un, ou lancez un appel audio.'
				: 'Aucun micro détecté. Branchez-en un puis réessayez.';
		case 'NotReadableError':
		case 'AbortError':
			return `${wantsVideo ? 'Le micro ou la caméra est' : 'Le micro est'} déjà utilisé par une autre application.`;
		default:
			return `Impossible d'accéder à ${devices}.`;
	}
}

/** Arrête toutes les pistes : les voyants de la caméra et du micro s'éteignent aussitôt. */
export function stopStream(stream: MediaStream | null | undefined) {
	stream?.getTracks().forEach((track) => track.stop());
}
