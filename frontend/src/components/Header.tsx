import { useEffect, useRef, useState } from 'preact/hooks';
import { useLocation } from 'preact-iso';
import Logo from '../assets/chat-isen-logo.png';
import { logout, type User } from '../api/client';
import type { SocketStatus } from '../api/socket';
import './Header.css';

interface Props {
	/** Utilisateur connecté (GET /auth/me), chargé par la page de chat. */
	user: User | null;
	/** État de la connexion temps réel, affiché en pastille sur l'avatar. */
	connectionStatus: SocketStatus;
}

const STATUS_LABELS: Record<SocketStatus, string> = {
	open: 'Connecté',
	connecting: 'Connexion…',
	closed: 'Hors ligne',
};

/**
 * Barre flottante en haut de la page de chat : logo à gauche,
 * bouton profil et bouton de déconnexion à droite.
 */
export function Header({ user, connectionStatus }: Props) {
	const { route } = useLocation();
	const [isMenuOpen, setIsMenuOpen] = useState(false);
	const [isLoggingOut, setIsLoggingOut] = useState(false);
	const profileRef = useRef<HTMLDivElement>(null);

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
		// Révoque le refresh token côté backend et efface l'access token local.
		await logout();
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
						aria-label={`${name ? `Profil de ${name}` : 'Profil utilisateur'} (${STATUS_LABELS[connectionStatus]})`}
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
						<span class={`topbar-status-dot is-${connectionStatus}`} aria-hidden="true" />
					</button>

					{isMenuOpen && (
						<div class="topbar-menu" id="topbar-profile-menu">
							<p class="topbar-menu-name">{name || 'Utilisateur'}</p>
							<p class={`topbar-menu-status is-${connectionStatus}`}>
								<span class="topbar-status-dot" aria-hidden="true" />
								{STATUS_LABELS[connectionStatus]}
							</p>
							{user?.email && <p class="topbar-menu-email">{user.email}</p>}
							{user?.id && (
								<p class="topbar-menu-id">
									Votre identifiant (à partager pour être ajouté à une conversation) :
									<code>{user.id}</code>
								</p>
							)}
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
