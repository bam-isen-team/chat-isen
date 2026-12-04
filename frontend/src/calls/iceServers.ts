import { getIceServers } from '../api/client';
import { callsMode } from './mode';

/** Repli si le backend ne renvoie aucun serveur (STUN/TURN non configurés) : STUN public, sans relais TURN. */
const FALLBACK_STUN: RTCIceServer[] = [{ urls: 'stun:stun.l.google.com:19302' }];

/**
 * Serveurs ICE (STUN/TURN) à utiliser pour un appel.
 * Appelé pour chaque appel, une fois son identifiant connu (après « ringing »
 * côté appelant, au moment d'accepter côté appelé) : les identifiants TURN du
 * backend sont propres à l'utilisateur et temporaires.
 */
export async function loadIceServers(callId: string): Promise<RTCIceServer[]> {
	// Faux serveur (développement) : deux onglets d'une même machine n'ont pas besoin de STUN.
	if (callsMode === 'fake') return [];
	const response = await getIceServers(callId);
	// Une erreur (403, 409 : appel terminé entre-temps) remonte : l'appel ne peut pas continuer.
	return response.ice_servers.length ? response.ice_servers : FALLBACK_STUN;
}
