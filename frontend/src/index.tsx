import { render } from 'preact';
import { LocationProvider, Router, Route, hydrate, prerender as ssr, useLocation } from 'preact-iso';

// Variables de couleurs et de police, chargées avant le CSS des pages.
import './styles/tokens.css';
import './styles/base.css';

import { Login } from './pages/Login/Login.jsx';
import { NotFound } from './pages/_404.jsx';
import { Registration } from './pages/Registration/Registration.jsx';
import { Chat } from './pages/Chat/Chat.jsx';

/**
 * Note dans le HTML pré-rendu la page qu'il contient (data-route), pour que le
 * client sache s'il peut l'hydrater (voir plus bas).
 */
function Main({ children }) {
	const { path } = useLocation();
	return <main data-route={path}>{children}</main>;
}

export function App() {
	return (
		<LocationProvider>
			<Main>
				<Router>
					<Route path="/" component={Login} />
					<Route path="/registration" component={Registration} />
					<Route default component={NotFound} />
					<Route path="/chat" component={Chat} />
				</Router>
			</Main>
		</LocationProvider>
	);
}

/** « /chat/ » et « /chat » désignent la même page. */
function normalizePath(path: string) {
	return path.length > 1 ? path.replace(/\/+$/, '') : path;
}

if (typeof window !== 'undefined') {
	const root = document.getElementById('app');
	const prerenderedRoute = root.querySelector('main')?.getAttribute('data-route');

	// L'hébergeur renvoie index.html (la page de login pré-rendue) pour toute URL
	// sans fichier HTML dédié. Hydrater ce HTML avec une autre page garde les
	// attributs du login (ex. class="login-page") : la page s'affiche mal.
	// Dans ce cas on vide le conteneur et on fait un rendu complet.
	if (prerenderedRoute && normalizePath(prerenderedRoute) === normalizePath(location.pathname)) {
		hydrate(<App />, root);
	} else {
		root.textContent = '';
		render(<App />, root);
	}
}

export async function prerender(data) {
	return await ssr(<App {...data} />);
}
