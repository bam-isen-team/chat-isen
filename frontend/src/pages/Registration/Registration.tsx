import type { TargetedSubmitEvent } from 'preact';
import { useState } from 'preact/hooks';
import { useLocation } from 'preact-iso';
import './Registration.css';
import Logo from '../../assets/chat-isen-logo.png';

const API_BASE_URL = (import.meta.env.VITE_API_BASE_URL ?? '').replace(/\/$/, '');

interface RegistrationResponse {
    access_token: string;
    user: {
        id: string;
        username: string;
        email: string;
        display_name: string;
    };
}

interface RegistrationError {
    error: string;
}

export function Registration() {
    const [errorMessage, setErrorMessage] = useState('');
    const [successMessage, setSuccessMessage] = useState('');
    const [isSubmitting, setIsSubmitting] = useState(false);
    const [password, setPassword] = useState('');
    const [confirmPassword, setConfirmPassword] = useState('');
    const passwordsMismatch = confirmPassword !== '' && confirmPassword !== password;
    const { route } = useLocation();

    async function handleSubmit(event: TargetedSubmitEvent<HTMLFormElement>) {
        event.preventDefault();
        const formData = new FormData(event.currentTarget);

        setErrorMessage('');
        setSuccessMessage('');

        // Garde-fou : on n'appelle jamais l'API si les deux mots de passe diffèrent.
        if (password !== confirmPassword) {
            document.getElementById('registration-confirm-password')?.focus();
            return;
        }

        setIsSubmitting(true);

        try {
            const response = await fetch(`${API_BASE_URL}/auth/register`, {
                method: 'POST',
                credentials: 'include',
                headers: { 'Content-Type': 'application/json' },
                body: JSON.stringify({
                    username: formData.get('username')?.toString() ?? '',
                    email: formData.get('email')?.toString() ?? '',
                    password,
                }),
            });

            if (response.status === 201) {
                const result: RegistrationResponse = await response.json();
                setSuccessMessage(`Registration successful. Welcome, ${result.user.display_name}!`);
                // Le backend connecte directement le nouvel utilisateur.
                sessionStorage.setItem('access_token', result.access_token);
                route('/chat');
                return;
            }

            if (response.status === 400) {
                const result: RegistrationError = await response.json();
                setErrorMessage(result.error);
                return;
            }

            if (response.status === 409) {
                setErrorMessage('Unable to create an account with these details. If you already have an account, sign in.');
                return;
            }

            setErrorMessage(`Registration failed (HTTP ${response.status}).`);
        } catch (error) {
            setErrorMessage(
                error instanceof Error ? `Unable to register: ${error.message}` : 'Unable to register.',
            );
        } finally {
            setIsSubmitting(false);
        }
    }

    return (
        <div class="registration-page">
            <img class="registration-logo" src={Logo} alt="ChatISEN logo" height="160" width="160" />
            <div class="registration-card">
                <h1 class="registration-card-header">Registration Page</h1>
                <div class="registration-card-body">
                    <p class="registration-intro">
                        Welcome to the registration page! Please fill out the form below to create an account.
                    </p>
                    <form class="registration-form" onSubmit={handleSubmit}>
                        <label class="registration-label" for="registration-username">Username:</label>
                        <input
                            class="registration-input"
                            type="text"
                            id="registration-username"
                            name="username"
                            autoComplete="username"
                            required
                        />
                        <label class="registration-label" for="registration-email">Email:</label>
                        <input
                            class="registration-input"
                            type="email"
                            id="registration-email"
                            name="email"
                            autoComplete="email"
                            required
                        />
                        <label class="registration-label" for="registration-password">Password:</label>
                        <input
                            class="registration-input"
                            type="password"
                            id="registration-password"
                            name="password"
                            autoComplete="new-password"
                            required
                            value={password}
                            onInput={(event) => setPassword(event.currentTarget.value)}
                        />
                        <label class="registration-label" for="registration-confirm-password">
                            Confirm password:
                        </label>
                        {/* Pas d'attribut name : ce champ n'est jamais envoyé au backend. */}
                        <input
                            class="registration-input"
                            type="password"
                            id="registration-confirm-password"
                            autoComplete="new-password"
                            required
                            value={confirmPassword}
                            onInput={(event) => setConfirmPassword(event.currentTarget.value)}
                            aria-invalid={passwordsMismatch}
                            aria-describedby={passwordsMismatch ? 'registration-confirm-password-error' : undefined}
                        />
                        <div aria-live="polite">
                            {passwordsMismatch && (
                                <p
                                    class="registration-message registration-message--error"
                                    id="registration-confirm-password-error"
                                >
                                    Passwords do not match.
                                </p>
                            )}
                        </div>
                        {errorMessage && (
                            <p class="registration-message registration-message--error" role="alert">
                                {errorMessage}
                            </p>
                        )}
                        {successMessage && (
                            <p class="registration-message registration-message--success" role="status">
                                {successMessage}
                            </p>
                        )}
                        <button class="registration-button" type="submit" disabled={isSubmitting || passwordsMismatch}>
                            {isSubmitting ? 'Registering...' : 'Register'}
                        </button>
                        <h2 class="registration-switch">
                            Already Registered? <a href="/">Sign In</a>
                        </h2>
                    </form>
                </div>
            </div>
        </div>
    );
}
