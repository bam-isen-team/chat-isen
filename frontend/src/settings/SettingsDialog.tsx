import type { ComponentChildren } from 'preact';
import { useEffect, useId, useRef, useState } from 'preact/hooks';
import { enableNotifications, notificationState, sendTestNotification, type NotificationState } from './notifications';
import type { Density, TextSize, ThemeMode } from './settings';
import { useSettings } from './store';

interface Props {
	onClose: () => void;
}

const FOCUSABLE = 'button:not([disabled]), input:not([disabled]), [href], select, [tabindex]:not([tabindex="-1"])';

interface Choice<T extends string> {
	value: T;
	label: string;
}

const THEME_CHOICES: Choice<ThemeMode>[] = [
	{ value: 'light', label: 'Clair' },
	{ value: 'dark', label: 'Sombre' },
	{ value: 'auto', label: 'Automatique' },
];

const TEXT_SIZE_CHOICES: Choice<TextSize>[] = [
	{ value: 'small', label: 'Petite' },
	{ value: 'medium', label: 'Moyenne' },
	{ value: 'large', label: 'Grande' },
];

const DENSITY_CHOICES: Choice<Density>[] = [
	{ value: 'compact', label: 'Compact' },
	{ value: 'comfortable', label: 'Aéré' },
];

/** Groupe de choix exclusifs (boutons radio présentés en segments). */
function Segmented<T extends string>(props: {
	legend: string;
	hint?: ComponentChildren;
	name: string;
	value: T;
	choices: Choice<T>[];
	onChange: (value: T) => void;
}) {
	return (
		<fieldset class="settings-group">
			<legend>{props.legend}</legend>
			{props.hint && <p class="settings-hint">{props.hint}</p>}
			<div class="settings-segments">
				{props.choices.map((choice) => (
					<label key={choice.value} class="settings-segment">
						<input
							type="radio"
							name={props.name}
							value={choice.value}
							checked={props.value === choice.value}
							onChange={() => props.onChange(choice.value)}
						/>
						<span>{choice.label}</span>
					</label>
				))}
			</div>
		</fieldset>
	);
}

/** Ligne avec interrupteur (case à cocher présentée comme un interrupteur). */
function ToggleRow(props: {
	label: string;
	hint?: ComponentChildren;
	checked: boolean;
	onChange: (checked: boolean) => void;
	children?: ComponentChildren;
}) {
	const id = useId();
	return (
		<div class="settings-row">
			<label for={id} class="settings-row-text">
				<span class="settings-row-label">{props.label}</span>
				{props.hint && <span class="settings-hint">{props.hint}</span>}
			</label>
			<input
				id={id}
				type="checkbox"
				role="switch"
				class="settings-switch"
				checked={props.checked}
				onChange={(e) => props.onChange(e.currentTarget.checked)}
			/>
			{props.children}
		</div>
	);
}

/**
 * Fenêtre de paramètres, affichée par-dessus le chat sur un fond flouté.
 * Accessible : role="dialog" + aria-modal, focus piégé dans la fenêtre,
 * fermeture par Échap ou clic sur le fond. Le retour du focus au bouton
 * d'ouverture est géré par SettingsControls.
 */
export function SettingsDialog({ onClose }: Props) {
	const { settings, update, reset } = useSettings();
	const dialogRef = useRef<HTMLDivElement>(null);
	const closeRef = useRef<HTMLButtonElement>(null);
	const titleId = useId();
	const [permission, setPermission] = useState<NotificationState>('default');
	const [notificationMessage, setNotificationMessage] = useState('');
	const [testing, setTesting] = useState(false);

	// Focus dans la fenêtre à l'ouverture, état des notifications du navigateur.
	useEffect(() => {
		closeRef.current?.focus();
		setPermission(notificationState());
	}, []);

	// Échap ferme la fenêtre même si le focus a quitté la fenêtre.
	useEffect(() => {
		function closeOnEscape(event: KeyboardEvent) {
			if (event.key === 'Escape') onClose();
		}
		document.addEventListener('keydown', closeOnEscape);
		return () => document.removeEventListener('keydown', closeOnEscape);
	}, [onClose]);

	function handleKeyDown(event: KeyboardEvent) {
		if (event.key !== 'Tab') return;
		// Focus piégé : Tab et Maj+Tab tournent à l'intérieur de la fenêtre.
		const focusable = [...(dialogRef.current?.querySelectorAll<HTMLElement>(FOCUSABLE) ?? [])];
		if (focusable.length === 0) return;
		const first = focusable[0];
		const last = focusable[focusable.length - 1];
		const activeElement = document.activeElement;
		if (event.shiftKey && (activeElement === first || !dialogRef.current?.contains(activeElement))) {
			event.preventDefault();
			last.focus();
		} else if (!event.shiftKey && (activeElement === last || !dialogRef.current?.contains(activeElement))) {
			event.preventDefault();
			first.focus();
		}
	}

	async function handleNotificationsChange(checked: boolean) {
		setNotificationMessage('');
		if (!checked) {
			update({ notifications: false });
			return;
		}
		// La permission n'est demandée que maintenant, à la suite du clic.
		const result = await enableNotifications();
		setPermission(notificationState());
		setNotificationMessage(result.message);
		update({ notifications: result.ok });
	}

	async function handleTest() {
		setTesting(true);
		setNotificationMessage('Changez d’onglet : la notification arrive dans 3 secondes…');
		const message = await sendTestNotification();
		setNotificationMessage(message);
		setTesting(false);
	}

	const notificationsBlocked = permission === 'unsupported' || permission === 'denied';
	const notificationsRevoked = settings.notifications && notificationsBlocked;
	const notificationStatus =
		permission === 'unsupported'
			? 'Votre navigateur ne prend pas en charge les notifications.'
			: permission === 'denied'
				? 'Les notifications sont bloquées pour ce site dans votre navigateur.'
				: '';

	return (
		<div
			class="settings-overlay"
			onMouseDown={(event) => {
				if (event.target === event.currentTarget) onClose();
			}}
		>
			<div
				class="settings-dialog"
				role="dialog"
				aria-modal="true"
				aria-labelledby={titleId}
				ref={dialogRef}
				onKeyDown={handleKeyDown}
			>
				<header class="settings-header">
					<h2 id={titleId}>Paramètres</h2>
					<button
						type="button"
						class="settings-close"
						ref={closeRef}
						aria-label="Fermer les paramètres"
						onClick={onClose}
					>
						<svg aria-hidden="true" viewBox="0 0 24 24" width="20" height="20">
							<path d="M6 6l12 12M18 6L6 18" fill="none" stroke="currentColor" stroke-width="2.5" stroke-linecap="round" />
						</svg>
					</button>
				</header>

				<div class="settings-body">
					<section class="settings-section" aria-labelledby={`${titleId}-appearance`}>
						<h3 id={`${titleId}-appearance`}>Apparence</h3>
						<Segmented
							legend="Thème"
							hint="« Automatique » suit le thème de votre système."
							name="settings-theme"
							value={settings.theme}
							choices={THEME_CHOICES}
							onChange={(theme) => update({ theme })}
						/>
						<Segmented
							legend="Taille du texte"
							name="settings-text-size"
							value={settings.textSize}
							choices={TEXT_SIZE_CHOICES}
							onChange={(textSize) => update({ textSize })}
						/>
						<Segmented
							legend="Densité des messages"
							name="settings-density"
							value={settings.density}
							choices={DENSITY_CHOICES}
							onChange={(density) => update({ density })}
						/>
					</section>

					<section class="settings-section" aria-labelledby={`${titleId}-chat`}>
						<h3 id={`${titleId}-chat`}>Conversations</h3>
						<ToggleRow
							label="Afficher le panneau des membres"
							hint="Au chargement du chat, sur grand écran."
							checked={settings.membersPanelDefault}
							onChange={(membersPanelDefault) => update({ membersPanelDefault })}
						/>
						<ToggleRow
							label="Accusés « Vu »"
							hint="Montre sous votre dernier message qu'il a été lu."
							checked={settings.showSeen}
							onChange={(showSeen) => update({ showSeen })}
						/>
					</section>

					<section class="settings-section" aria-labelledby={`${titleId}-notifications`}>
						<h3 id={`${titleId}-notifications`}>Notifications</h3>
						<ToggleRow
							label="Notifications dans le navigateur"
							hint="Seulement quand l'onglet n'est pas au premier plan."
							checked={settings.notifications && permission === 'granted'}
							onChange={(checked) => void handleNotificationsChange(checked)}
						/>
						<p class="settings-status" role="status">
							{notificationMessage ||
								(notificationsRevoked
									? `${notificationStatus} Elles resteront désactivées tant que vous ne les autorisez pas.`
									: notificationStatus)}
						</p>
						{settings.notifications && permission === 'granted' && (
							<button type="button" class="settings-test" onClick={() => void handleTest()} disabled={testing}>
								Envoyer une notification de test
							</button>
						)}
					</section>
				</div>

				<footer class="settings-footer">
					<button type="button" class="settings-reset" onClick={reset}>
						Réinitialiser
					</button>
					<button type="button" class="settings-done" onClick={onClose}>
						Terminé
					</button>
				</footer>
			</div>
		</div>
	);
}
