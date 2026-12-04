import { useEffect } from 'preact/hooks';
import { CallView } from './CallView';
import { IncomingCallBanner } from './IncomingCallBanner';
import type { CallController } from './useCall';
import './calls.css';

interface Props {
	call: CallController;
	nameOf: (userId: string) => string;
	titleOf: (conversationId: string) => string;
	isGroup: (conversationId: string) => boolean;
}

const NOTICE_DURATION_MS = 6000;

/** Tout ce que l'appel affiche par-dessus le chat : appel entrant, appel en cours, messages. */
export function CallLayer({ call, nameOf, titleOf, isGroup }: Props) {
	const { state } = call;
	const title = state.conversationId ? titleOf(state.conversationId) : 'Appel';

	// Les informations de fin d'appel disparaissent d'elles-mêmes.
	useEffect(() => {
		if (!state.notice || state.phase !== 'idle') return;
		const timer = setTimeout(call.dismissMessage, NOTICE_DURATION_MS);
		return () => clearTimeout(timer);
	}, [state.notice, state.phase]);

	const inCall = state.phase === 'starting' || state.phase === 'outgoing' || state.phase === 'joining' || state.phase === 'active';
	const message = state.error || state.notice;

	return (
		<>
			{state.phase === 'incoming' && state.incoming && (
				<IncomingCallBanner
					info={state.incoming}
					callerName={nameOf(state.incoming.callerId)}
					groupTitle={isGroup(state.incoming.conversationId) ? title : null}
					error={state.error}
					onAccept={() => void call.accept()}
					onDecline={call.decline}
				/>
			)}
			{inCall && <CallView call={call} title={title} nameOf={nameOf} />}
			{message && !(state.phase === 'incoming') && (
				<div class={`call-toast${state.error ? ' is-error' : ''}`} role={state.error ? 'alert' : 'status'}>
					<span>{message}</span>
					<button type="button" class="call-toast-close" aria-label="Fermer le message" onClick={call.dismissMessage}>
						×
					</button>
				</div>
			)}
		</>
	);
}
