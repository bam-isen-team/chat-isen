/**
 * Réglages de l'utilisateur : types, valeurs par défaut, lecture tolérante du
 * localStorage et application sur <html> (attributs data-*).
 *
 * Aucun accès à window / document hors des fonctions appelées côté navigateur :
 * ce fichier est aussi chargé pendant le prérendu (Node).
 */

export type ThemeMode = 'light' | 'dark' | 'auto';
export type TextSize = 'small' | 'medium' | 'large';
export type Density = 'comfortable' | 'compact';

export interface Settings {
	/** Clair, sombre, ou selon le système (suit prefers-color-scheme en direct). */
	theme: ThemeMode;
	textSize: TextSize;
	/** « comfortable » = aéré, « compact » = messages plus serrés. */
	density: Density;
	/** Notifications du navigateur pour les nouveaux messages (si l'onglet n'est pas au premier plan). */
	notifications: boolean;
	/** Afficher le panneau des membres à l'ouverture du chat (grands écrans). */
	membersPanelDefault: boolean;
	/** Afficher la mention « Vu » sous mon dernier message lu. */
	showSeen: boolean;
}

/** Valeurs par défaut : le rendu historique de l'application (thème clair). */
export const DEFAULT_SETTINGS: Settings = {
	theme: 'light',
	textSize: 'medium',
	density: 'comfortable',
	notifications: false,
	membersPanelDefault: true,
	showSeen: true,
};

/**
 * Clé du localStorage. Le script inline de index.html lit la même clé
 * (thème, taille du texte, densité) avant le premier rendu.
 */
export const STORAGE_KEY = 'chatisen.settings';

const THEMES: readonly ThemeMode[] = ['light', 'dark', 'auto'];
const TEXT_SIZES: readonly TextSize[] = ['small', 'medium', 'large'];
const DENSITIES: readonly Density[] = ['comfortable', 'compact'];

function oneOf<T extends string>(value: unknown, allowed: readonly T[], fallback: T): T {
	return typeof value === 'string' && (allowed as readonly string[]).includes(value)
		? (value as T)
		: fallback;
}

function bool(value: unknown, fallback: boolean): boolean {
	return typeof value === 'boolean' ? value : fallback;
}

/** Valide chaque champ : une valeur absente, ancienne ou corrompue retombe sur sa valeur par défaut. */
export function parseSettings(raw: unknown): Settings {
	const source = raw && typeof raw === 'object' ? (raw as Record<string, unknown>) : {};
	return {
		theme: oneOf(source.theme, THEMES, DEFAULT_SETTINGS.theme),
		textSize: oneOf(source.textSize, TEXT_SIZES, DEFAULT_SETTINGS.textSize),
		density: oneOf(source.density, DENSITIES, DEFAULT_SETTINGS.density),
		notifications: bool(source.notifications, DEFAULT_SETTINGS.notifications),
		membersPanelDefault: bool(source.membersPanelDefault, DEFAULT_SETTINGS.membersPanelDefault),
		showSeen: bool(source.showSeen, DEFAULT_SETTINGS.showSeen),
	};
}

export function loadSettings(): Settings {
	try {
		const text = localStorage.getItem(STORAGE_KEY);
		return parseSettings(text ? JSON.parse(text) : null);
	} catch {
		// Stockage indisponible (navigation privée, quota) ou JSON invalide.
		return { ...DEFAULT_SETTINGS };
	}
}

export function saveSettings(settings: Settings) {
	try {
		localStorage.setItem(STORAGE_KEY, JSON.stringify(settings));
	} catch {
		// Les réglages restent appliqués pour la session, simplement non mémorisés.
	}
}

export function prefersDark(): boolean {
	return typeof matchMedia === 'function' && matchMedia('(prefers-color-scheme: dark)').matches;
}

/** Thème réellement affiché : « auto » suit le système. */
export function resolveTheme(mode: ThemeMode): 'light' | 'dark' {
	if (mode === 'auto') return prefersDark() ? 'dark' : 'light';
	return mode;
}

/** Pose le thème, la taille du texte et la densité sur <html> (voir styles/tokens.css). */
export function applySettings(settings: Settings) {
	const root = document.documentElement;
	const theme = resolveTheme(settings.theme);
	root.dataset.theme = theme;
	root.style.colorScheme = theme;
	root.dataset.textSize = settings.textSize;
	root.dataset.density = settings.density;
}
