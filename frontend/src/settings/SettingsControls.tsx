import { useRef, useState } from 'preact/hooks';
import './settings.css';
import { SettingsDialog } from './SettingsDialog';
import { ThemeSwitch } from './ThemeSwitch';

/**
 * Contrôles des paramètres du header : interrupteur clair / sombre et bouton
 * qui ouvre la fenêtre de paramètres par-dessus la page.
 */
export function SettingsControls() {
	const [isOpen, setIsOpen] = useState(false);
	const openerRef = useRef<HTMLButtonElement>(null);

	function close() {
		setIsOpen(false);
		// Retour du focus au bouton qui a ouvert la fenêtre.
		requestAnimationFrame(() => openerRef.current?.focus());
	}

	return (
		<>
			<ThemeSwitch />
			<button
				type="button"
				class="settings-open"
				ref={openerRef}
				aria-label="Paramètres"
				aria-haspopup="dialog"
				aria-expanded={isOpen}
				onClick={() => setIsOpen(true)}
			>
				<svg aria-hidden="true" viewBox="0 0 24 24" width="22" height="22">
					<path
						d="M12 15.5a3.5 3.5 0 1 0 0-7 3.5 3.5 0 0 0 0 7z"
						fill="none"
						stroke="currentColor"
						stroke-width="2"
					/>
					<path
						d="M19.4 13.5a7.7 7.7 0 0 0 0-3l2-1.5-2-3.5-2.3.9a7.6 7.6 0 0 0-2.6-1.5L14 2.5h-4l-.5 2.4A7.6 7.6 0 0 0 6.9 6.4L4.6 5.5l-2 3.5 2 1.5a7.7 7.7 0 0 0 0 3l-2 1.5 2 3.5 2.3-.9a7.6 7.6 0 0 0 2.6 1.5l.5 2.4h4l.5-2.4a7.6 7.6 0 0 0 2.6-1.5l2.3.9 2-3.5z"
						fill="none"
						stroke="currentColor"
						stroke-width="1.8"
						stroke-linejoin="round"
					/>
				</svg>
			</button>
			{isOpen && <SettingsDialog onClose={close} />}
		</>
	);
}
