/**
 * Choix de la signalisation :
 * - 'backend' : trames call:* du WebSocket du backend (par défaut en production) ;
 * - 'fake'    : faux serveur local entre onglets d'un même navigateur (par défaut en
 *               développement), pour tester l'interface sans backend d'appels.
 * Forçable avec VITE_CALLS_SIGNALING=backend|fake.
 */
export type CallsMode = 'backend' | 'fake';

const configured = import.meta.env.VITE_CALLS_SIGNALING as string | undefined;

export const callsMode: CallsMode =
	configured === 'backend' || configured === 'fake' ? configured : import.meta.env.DEV ? 'fake' : 'backend';
