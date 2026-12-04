/** Icônes des boutons d'appel (SVG décoratifs : le sens est porté par aria-label). */

export function PhoneIcon({ size = 22 }: { size?: number }) {
	return (
		<svg aria-hidden="true" viewBox="0 0 24 24" width={size} height={size}>
			<path
				d="M6.6 10.8a15 15 0 0 0 6.6 6.6l2.2-2.2a1 1 0 0 1 1-.25 11.4 11.4 0 0 0 3.6.57 1 1 0 0 1 1 1V20a1 1 0 0 1-1 1A17 17 0 0 1 3 4a1 1 0 0 1 1-1h3.5a1 1 0 0 1 1 1c0 1.25.2 2.45.57 3.57a1 1 0 0 1-.25 1z"
				fill="currentColor"
			/>
		</svg>
	);
}

export function HangUpIcon({ size = 24 }: { size?: number }) {
	return (
		<svg aria-hidden="true" viewBox="0 0 24 24" width={size} height={size}>
			<path
				d="M12 9c-1.6 0-3.15.25-4.6.72v3.1a1 1 0 0 1-.55.9l-2.5 1.25a1 1 0 0 1-1.2-.2L1.3 13.3a1 1 0 0 1-.06-1.33C3.55 9.1 7.5 7.5 12 7.5s8.45 1.6 10.76 4.47a1 1 0 0 1-.06 1.33l-1.85 1.47a1 1 0 0 1-1.2.2l-2.5-1.25a1 1 0 0 1-.55-.9v-3.1A14.6 14.6 0 0 0 12 9z"
				fill="currentColor"
			/>
		</svg>
	);
}

export function VideoIcon({ size = 22, off = false }: { size?: number; off?: boolean }) {
	return (
		<svg aria-hidden="true" viewBox="0 0 24 24" width={size} height={size}>
			<path d="M3 7a2 2 0 0 1 2-2h8a2 2 0 0 1 2 2v10a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2zm13 3.2 5-3v9.6l-5-3z" fill="currentColor" />
			{off && <path d="M3 3l18 18" stroke="currentColor" stroke-width="2.4" stroke-linecap="round" />}
		</svg>
	);
}

export function MicIcon({ size = 22, off = false }: { size?: number; off?: boolean }) {
	return (
		<svg aria-hidden="true" viewBox="0 0 24 24" width={size} height={size}>
			<rect x="9" y="3" width="6" height="11" rx="3" fill="currentColor" />
			<path d="M5.5 11.5a6.5 6.5 0 0 0 13 0M12 18v3" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" />
			{off && <path d="M3 3l18 18" stroke="currentColor" stroke-width="2.4" stroke-linecap="round" />}
		</svg>
	);
}

export function MinimizeIcon({ size = 20 }: { size?: number }) {
	return (
		<svg aria-hidden="true" viewBox="0 0 24 24" width={size} height={size}>
			<path d="M5 12h14" stroke="currentColor" stroke-width="2.6" stroke-linecap="round" />
		</svg>
	);
}

export function ExpandIcon({ size = 20 }: { size?: number }) {
	return (
		<svg aria-hidden="true" viewBox="0 0 24 24" width={size} height={size}>
			<path d="M4 9V4h5M20 9V4h-5M4 15v5h5M20 15v5h-5" fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round" />
		</svg>
	);
}
