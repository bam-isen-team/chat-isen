import { defineConfig } from 'vite';
import preact from '@preact/preset-vite';

// https://vitejs.dev/config/
export default defineConfig({
	envDir: '..',
	plugins: [
		preact({
			prerender: {
				enabled: true,
				renderTarget: '#app',
				// Chaque page doit avoir son propre HTML pré-rendu : sinon l'hébergeur
				// sert celui du login (voir src/index.tsx).
				additionalPrerenderRoutes: ['/404', '/chat'],
				previewMiddlewareEnabled: true,
				previewMiddlewareFallback: '/404',
			},
		}),
	],
	server: {
		proxy: {
			'/auth': {
				target: 'http://localhost:3000',
				changeOrigin: true,
			},
			'/users': {
				target: 'http://localhost:3000',
				changeOrigin: true,
			},
			'/conversations': {
				target: 'http://localhost:3000',
				changeOrigin: true,
			},
			'/ws': {
				target: 'ws://localhost:3000',
				ws: true,
				changeOrigin: true,
			},
		},
	},
});
