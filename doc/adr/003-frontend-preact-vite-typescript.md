# ADR-003: Web Client — Preact, TypeScript, and Vite

| | |
|---|---|
| **Status** | Accepted |
| **Date** | 2026-12-04 |
| **Deciders** | chat-isen team |
| **Scope** | Browser application, client-side navigation, build and static hosting |
| **Relates to** | ADR-001; `frontend/package.json`; `frontend/vite.config.ts` |

## Context

Chat ISEN is delivered as a browser application with interactive chat, authentication, and call controls. It needs a small client bundle, standard browser APIs for WebSocket and WebRTC, a development server that proxies API requests, and static build output that can be hosted independently from the backend.

The existing client uses Preact 11, TypeScript/TSX, `preact-iso`, and Vite. Its Vite preset prerenders the routes needed by the static hosting setup. The client uses CSS directly and does not currently require a large component or state-management framework.

## Decision

**We will build the browser client with Preact and TypeScript, using Vite for development and production builds.**

- Use Preact components and `preact-iso` for the current client-side route structure.
- Use TypeScript for application modules and TSX for UI components.
- Use Vite with `@preact/preset-vite` for development proxying, production bundling, and configured prerendering.
- Keep the output as static assets suitable for Firebase Hosting or another static host.

## Consequences

**Positive**

- Preact keeps the UI runtime small while retaining a familiar component model.
- TypeScript catches many interface and data-shape mistakes during development.
- Vite provides a short feedback loop and emits static assets without requiring a server-side rendering runtime.
- The same browser platform APIs can be used directly for WebSocket and WebRTC.

**Negative / accepted risks**

- Preact's smaller ecosystem may require compatibility checks when adding libraries written specifically for React.
- `preact/compat` path aliases are configured for React-shaped imports, so contributors must confirm that new packages work with Preact.
- Prerendering and client-side routes need coordinated hosting fallbacks; route configuration is part of the build behavior.
- The project does not share TypeScript types automatically with the Rust API; API contracts must stay aligned through schemas and documentation.

## Alternatives considered

**React with Vite** — rejected because:

- *Strengths*: the largest component ecosystem, broad hiring pool, and extensive documentation.
- *Reasons for rejection*: the current application favors a smaller runtime and does not need React-specific capabilities that justify the larger default client footprint.

**Vue or Svelte with Vite** — rejected because:

- *Strengths*: productive component models and mature build tooling; Svelte can also produce a small client.
- *Reasons for rejection*: either would require replacing the current Preact component model and retraining contributors without solving a present requirement that Preact cannot meet.

**Next.js or another full-stack React framework** — rejected because:

- *Strengths*: integrated server rendering, routing, and server-side features.
- *Reasons for rejection*: the backend is already a separate Rust API and the deployed client is static. A Node server-rendering tier would add operational complexity without a current need for server-only UI behavior.

**JavaScript without TypeScript** — rejected because:

- *Strengths*: less type syntax and no separate type-checking concepts for contributors to learn.
- *Reasons for rejection*: the chat and call APIs exchange structured events; static type checking helps keep these client-side contracts consistent as the application grows.

## References

- `frontend/package.json`, `frontend/tsconfig.json`, `frontend/vite.config.ts`
- `frontend/src/api/`, `frontend/src/calls/`
- `terraform/README.md` (Firebase Hosting)
