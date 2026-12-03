import { useSettings } from './store';

/**
 * Interrupteur clair / sombre du header : un clic bascule le thème affiché.
 * Il choisit explicitement « clair » ou « sombre » (le mode « automatique »
 * se règle dans la fenêtre des paramètres).
 */
export function ThemeSwitch() {
	const { resolvedTheme, update } = useSettings();
	const isDark = resolvedTheme === 'dark';

	return (
		<button
			type="button"
			role="switch"
			aria-checked={isDark}
			aria-label="Thème sombre"
			title={isDark ? 'Passer au thème clair' : 'Passer au thème sombre'}
			class={isDark ? 'theme-switch is-dark' : 'theme-switch'}
			onClick={() => update({ theme: isDark ? 'light' : 'dark' })}
		>
			<span class="theme-switch-knob" aria-hidden="true">
				<svg class="theme-switch-icon is-sun" viewBox="0 0 24 24" width="14" height="14">
					<circle cx="12" cy="12" r="4" fill="currentColor" />
					<path
						d="M12 2v3M12 19v3M2 12h3M19 12h3M4.9 4.9l2.1 2.1M17 17l2.1 2.1M4.9 19.1L7 17M17 7l2.1-2.1"
						fill="none"
						stroke="currentColor"
						stroke-width="2"
						stroke-linecap="round"
					/>
				</svg>
				<svg class="theme-switch-icon is-moon" viewBox="0 0 24 24" width="14" height="14">
					<path d="M20 14.5A8.5 8.5 0 0 1 9.5 4a8.5 8.5 0 1 0 10.5 10.5z" fill="currentColor" />
				</svg>
			</span>
		</button>
	);
}
