import { getIceServers } from '../api/client';
import { callsMode } from './mode';

/** Repli quand le backend ne fournit pas (encore) de serveurs : STUN public, sans relais TURN. */
const FALLBACK_STUN: RTCIceServer[] = [{ urls: 'stun:stun.l.google.com:19302' }];

/**
 * Serveurs ICE (STUN/TURN) à utiliser pour un appel.
 * Appelé au début de chaque appel : les identifiants TURN du backend sont temporaires.
 */
export async function loadIceServers(): Promise<RTCIceServer[]> {
	// Faux serveur (développement) : deux onglets d'une même machine n'ont pas besoin de STUN.
	if (callsMode === 'fake') return [];
	try {
		const response = await getIceServers();
		if (response.ice_servers?.length) return response.ice_servers;
	} catch {
		// Route absente ou injoignable : on retombe sur le STUN public.
	}
	return FALLBACK_STUN;
}
