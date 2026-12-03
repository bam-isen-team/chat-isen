/**
 * Store des réglages : un état unique pour toute l'application, enregistré dans
 * le localStorage, synchronisé entre onglets et appliqué sur <html>.
 *
 * Le premier rendu utilise toujours les valeurs par défaut (comme le prérendu) :
 * les vrais réglages sont lus juste après, pour que l'hydratation ne diverge pas.
 * Le thème, lui, est déjà posé avant le premier rendu par le script de index.html.
 */
import { useEffect, useState } from 'preact/hooks';
import {
	applySettings,
	DEFAULT_SETTINGS,
	loadSettings,
	resolveTheme,
	type Settings,
	saveSettings,
	STORAGE_KEY,
} from './settings';

let current: Settings = DEFAULT_SETTINGS;
let started = false;
const listeners = new Set<() => void>();

function notifyListeners() {
	for (const listener of listeners) listener();
}

/** Lecture initiale et écouteurs globaux (thème système, autres onglets), une seule fois. */
function start() {
	if (started || typeof window === 'undefined') return;
	started = true;
	current = loadSettings();
	applySettings(current);

	// « Automatique » : suit le thème du système en direct.
	if (typeof matchMedia === 'function') {
		matchMedia('(prefers-color-scheme: dark)').addEventListener('change', () => {
			if (current.theme !== 'auto') return;
			applySettings(current);
			notifyListeners();
		});
	}

	// Un réglage modifié dans un autre onglet s'applique ici aussi.
	window.addEventListener('storage', (event) => {
		if (event.key !== STORAGE_KEY) return;
		current = loadSettings();
		applySettings(current);
		notifyListeners();
	});
}

export function updateSettings(patch: Partial<Settings>) {
	start();
	current = { ...current, ...patch };
	saveSettings(current);
	applySettings(current);
	notifyListeners();
}

export function resetSettings() {
	updateSettings({ ...DEFAULT_SETTINGS });
}

export interface UseSettings {
	settings: Settings;
	/** Thème réellement affiché (« auto » résolu). */
	resolvedTheme: 'light' | 'dark';
	/** Vrai une fois les réglages enregistrés lus (après le premier rendu). */
	loaded: boolean;
	update: (patch: Partial<Settings>) => void;
	reset: () => void;
}

export function useSettings(): UseSettings {
	const [state, setState] = useState<{ settings: Settings; loaded: boolean }>({
		settings: DEFAULT_SETTINGS,
		loaded: false,
	});

	useEffect(() => {
		start();
		const sync = () => setState({ settings: current, loaded: true });
		sync();
		listeners.add(sync);
		return () => {
			listeners.delete(sync);
		};
	}, []);

	return {
		settings: state.settings,
		resolvedTheme: state.loaded ? resolveTheme(state.settings.theme) : 'light',
		loaded: state.loaded,
		update: updateSettings,
		reset: resetSettings,
	};
}
