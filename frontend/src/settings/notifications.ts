/**
 * Notifications du navigateur pour les nouveaux messages.
 *
 * La permission n'est demandée que lorsque l'utilisateur active l'option
 * (clic dans les réglages), jamais au chargement de la page.
 */

export type NotificationState = 'unsupported' | 'default' | 'granted' | 'denied';

export function notificationState(): NotificationState {
	if (typeof Notification === 'undefined') return 'unsupported';
	return Notification.permission;
}

export interface EnableResult {
	ok: boolean;
	/** Explication à afficher quand l'activation est impossible. */
	message: string;
}

/** Demande la permission (si besoin) à la suite d'un clic de l'utilisateur. */
export async function enableNotifications(): Promise<EnableResult> {
	let state = notificationState();
	if (state === 'unsupported') {
		return { ok: false, message: 'Votre navigateur ne prend pas en charge les notifications.' };
	}
	if (state === 'denied') {
		return {
			ok: false,
			message:
				'Les notifications sont bloquées pour ce site. Autorisez-les dans les réglages de votre navigateur, puis réessayez.',
		};
	}
	if (state === 'default') {
		try {
			state = (await Notification.requestPermission()) as NotificationState;
		} catch {
			return { ok: false, message: 'La demande d’autorisation a échoué. Réessayez.' };
		}
	}
	if (state === 'granted') return { ok: true, message: '' };
	return {
		ok: false,
		message:
			state === 'denied'
				? 'Les notifications ont été refusées. Autorisez-les dans les réglages de votre navigateur pour les activer.'
				: 'Vous n’avez pas répondu à la demande d’autorisation : les notifications restent désactivées.',
	};
}

/** Vrai quand l'utilisateur ne regarde pas le chat : onglet masqué ou fenêtre sans focus. */
export function isInBackground(): boolean {
	return document.visibilityState !== 'visible' || !document.hasFocus();
}

const BODY_MAX = 120;

export function showMessageNotification(options: {
	title: string;
	body: string;
	/** Une notification par conversation : la suivante remplace la précédente. */
	tag: string;
	onClick: () => void;
}) {
	if (notificationState() !== 'granted') return;
	const body = options.body.length > BODY_MAX ? `${options.body.slice(0, BODY_MAX)}…` : options.body;
	try {
		const notification = new Notification(options.title, { body, tag: options.tag, icon: '/logo-chat.svg' });
		notification.onclick = () => {
			window.focus();
			options.onClick();
			notification.close();
		};
	} catch {
		// Certains navigateurs (Android) n'autorisent que les notifications via service worker.
	}
}

/** Notification de test, envoyée après un court délai pour laisser le temps de changer d'onglet. */
export function sendTestNotification(delayMs = 3000): Promise<string> {
	return new Promise((resolve) => {
		if (notificationState() !== 'granted') {
			resolve("L'autorisation du navigateur n'est pas accordée pour ce site.");
			return;
		}
		setTimeout(() => {
			try {
				const n = new Notification('ChatISEN', { body: 'Les notifications fonctionnent.', icon: '/logo-chat.svg' });
				n.onshow = () => resolve('Notification envoyée.');
				n.onerror = () => resolve("Le navigateur a refusé d'afficher la notification.");
				// Pas d'événement « show » (certains systèmes) : on conclut quand même.
				setTimeout(() => resolve('Notification envoyée. Si rien ne s’affiche, vérifiez les notifications du système (mode Ne pas déranger, assistant de concentration).'), 1500);
			} catch {
				resolve("Ce navigateur n'autorise pas ce type de notification.");
			}
		}, delayMs);
	});
}
