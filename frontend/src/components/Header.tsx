import { useEffect, useRef, useState } from 'preact/hooks';
import { useLocation } from 'preact-iso';
import Logo from '../assets/chat-isen-logo.png';
import './Header.css';

const API_BASE_URL = (import.meta.env.VITE_API_BASE_URL ?? '').replace(/\/$/, '');

interface CurrentUser {
	username: string;
	email: string;
	display_name: string;
}

/**
 * Barre flottante en haut de la page de chat : logo à gauche,
 * bouton profil et bouton de déconnexion à droite.
 */
export function Header() {
	const { route } = useLocation();
	const [user, setUser] = useState<CurrentUser | null>(null);
	const [isMenuOpen, setIsMenuOpen] = useState(false);
	const [isLoggingOut, setIsLoggingOut] = useState(false);
	const profileRef = useRef<HTMLDivElement>(null);

	// Profil de l'utilisateur connecté (GET /auth/me), pour l'initiale de l'avatar.
	useEffect(() => {
		const token = sessionStorage.getItem('access_token');
		if (!token) return;

		const controller = new AbortController();
		fetch(`${API_BASE_URL}/auth/me`, {
			headers: { Authorization: `Bearer ${token}` },
			signal: controller.signal,
		})
			.then((response) => (response.ok ? response.json() : null))
			.then((result: CurrentUser | null) => {
				if (result) setUser(result);
			})
			.catch(() => {
				// Pas de profil : l'avatar garde son icône par défaut.
			});

		return () => controller.abort();
	}, []);

	// Ferme le menu profil sur Échap ou sur un clic en dehors.
	useEffect(() => {
		if (!isMenuOpen) return;

		function handleKeyDown(event: KeyboardEvent) {
			if (event.key === 'Escape') setIsMenuOpen(false);
		}
		function handlePointerDown(event: PointerEvent) {
			if (!profileRef.current?.contains(event.target as Node)) setIsMenuOpen(false);
		}

		document.addEventListener('keydown', handleKeyDown);
		document.addEventListener('pointerdown', handlePointerDown);
		return () => {
			document.removeEventListener('keydown', handleKeyDown);
			document.removeEventListener('pointerdown', handlePointerDown);
		};
	}, [isMenuOpen]);

	async function handleLogout() {
		setIsLoggingOut(true);
		try {
			// Révoque le refresh token côté backend ; on déconnecte même si l'appel échoue.
			await fetch(`${API_BASE_URL}/auth/logout`, { method: 'POST', credentials: 'include' });
		} catch {
			// Backend injoignable : la session locale est quand même effacée.
		}
		sessionStorage.removeItem('access_token');
		route('/');
	}

	const name = user?.display_name || user?.username || '';
	const initial = name.trim().charAt(0).toUpperCase();

	return (
		<header class="topbar">
			<a class="topbar-brand" href="/chat" aria-label="ChatISEN, accueil du chat">
				<img src={Logo} alt="" height="40" width="40" />
				<span class="topbar-title">ChatISEN</span>
			</a>

			<div class="topbar-actions">
				<div class="topbar-profile" ref={profileRef}>
					<button
						type="button"
						class="topbar-avatar"
						aria-label={name ? `Profil de ${name}` : 'Profil utilisateur'}
						aria-haspopup="true"
						aria-expanded={isMenuOpen}
						aria-controls="topbar-profile-menu"
						onClick={() => setIsMenuOpen((open) => !open)}
					>
						{initial ? (
							<span aria-hidden="true">{initial}</span>
						) : (
							<svg aria-hidden="true" viewBox="0 0 24 24" width="22" height="22">
								<circle cx="12" cy="8" r="4" fill="currentColor" />
								<path d="M4 21a8 8 0 0 1 16 0z" fill="currentColor" />
							</svg>
						)}
					</button>

					{isMenuOpen && (
						<div class="topbar-menu" id="topbar-profile-menu">
							<p class="topbar-menu-name">{name || 'Utilisateur'}</p>
							{user?.email && <p class="topbar-menu-email">{user.email}</p>}
						</div>
					)}
				</div>

				<button
					type="button"
					class="topbar-logout"
					onClick={handleLogout}
					disabled={isLoggingOut}
				>
					Log out
				</button>
			</div>
		</header>
	);
}
