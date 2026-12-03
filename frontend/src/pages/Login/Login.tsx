import type { TargetedSubmitEvent } from 'preact';
import { useState } from 'preact/hooks';
import { useLocation } from 'preact-iso';
import Logo from '../../assets/chat-isen-logo.png';
import './Login.css';

const API_BASE_URL = (import.meta.env.VITE_API_BASE_URL ?? '').replace(/\/$/, '');

interface LoginResponse {
	access_token: string;
	user: {
		id: string;
		username: string;
		email: string;
		display_name: string;
	};
}

interface LoginError {
	error: string;
}

export function Login() {
	const [errorMessage, setErrorMessage] = useState('');
	const [isSubmitting, setIsSubmitting] = useState(false);
	const { route } = useLocation();

	async function handleSubmit(event: TargetedSubmitEvent<HTMLFormElement>) {
		event.preventDefault();
		const formData = new FormData(event.currentTarget);

		setErrorMessage('');
		setIsSubmitting(true);

		try {
			const response = await fetch(`${API_BASE_URL}/auth/login`, {
				method: 'POST',
				// Laisse le navigateur enregistrer le cookie HttpOnly du refresh token.
				credentials: 'include',
				headers: { 'Content-Type': 'application/json' },
				body: JSON.stringify({
					email: formData.get('email')?.toString() ?? '',
					password: formData.get('password')?.toString() ?? '',
				}),
			});

			if (response.ok) {
				const result: LoginResponse = await response.json();
				sessionStorage.setItem('access_token', result.access_token);
				route('/chat');
				return;
			}

			if (response.status === 401) {
				setErrorMessage('Email or password is incorrect.');
				return;
			}

			const result = (await response.json().catch(() => null)) as LoginError | null;
			setErrorMessage(
				result?.error ?? `Login failed (HTTP ${response.status}). Please try again.`,
			);
		} catch (error) {
			setErrorMessage(
				error instanceof Error
					? `Unable to login: ${error.message}`
					: 'Unable to login. Please try again.',
			);
		} finally {
			setIsSubmitting(false);
		}
	}

	return (
		<div class="login-page">
			<img class="login-logo" src={Logo} alt="ChatISEN logo" height="160" width="160" />
			<h1 class="login-title">Welcome to Your ISEN Chat App</h1>
			<form class="login-card" onSubmit={handleSubmit}>
				<h2 class="login-card-header">Login</h2>
				<div class="login-card-body">
					<label class="login-label" for="login-email">Email:</label>
					<input
						class="login-input"
						type="email"
						id="login-email"
						name="email"
						autoComplete="email"
						required
					/>
					<label class="login-label" for="login-password">Password:</label>
					<input
						class="login-input"
						type="password"
						id="login-password"
						name="password"
						autoComplete="current-password"
						required
					/>
					{errorMessage && (
						<p class="login-error" role="alert">
							{errorMessage}
						</p>
					)}
					<button class="login-button" type="submit" disabled={isSubmitting}>
						{isSubmitting ? 'Logging in...' : 'Log In'}
					</button>
					<h3 class="login-switch">
						Not Registered? <a href="/registration">Sign Up</a>
					</h3>
				</div>
			</form>
		</div>
	);
}
