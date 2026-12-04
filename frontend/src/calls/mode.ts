/**
 * Choix de la signalisation :
 * - 'backend' : trames call:* / webrtc:* du WebSocket du backend (par défaut) ;
 * - 'fake'    : faux serveur local entre onglets d'un même navigateur, pour travailler
 *               sur l'interface sans backend (VITE_CALLS_SIGNALING=fake).
 */
export type CallsMode = 'backend' | 'fake';

const configured = import.meta.env.VITE_CALLS_SIGNALING as string | undefined;

export const callsMode: CallsMode = configured === 'fake' ? 'fake' : 'backend';
