import { useEffect, useRef } from 'preact/hooks';
import { HangUpIcon, PhoneIcon } from './icons';
import type { IncomingCallInfo } from './types';

interface Props {
	info: IncomingCallInfo;
	callerName: string;
	/** Nom du groupe pour un appel de groupe. */
	groupTitle: string | null;
	error: string;
	onAccept: () => void;
	onDecline: () => void;
}

/** Bandeau d'appel entrant : Accepter ou Refuser. */
export function IncomingCallBanner({ info, callerName, groupTitle, error, onAccept, onDecline }: Props) {
	const acceptRef = useRef<HTMLButtonElement>(null);

	// Le bouton Accepter prend le focus : Entrée répond, Tab mène à Refuser.
	useEffect(() => {
		acceptRef.current?.focus();
	}, []);

	const kind = info.callType === 'video' ? "à un appel vidéo" : "à un appel audio";
	return (
		<div class="call-incoming" role="alertdialog" aria-labelledby="call-incoming-title" aria-describedby="call-incoming-text">
			<p id="call-incoming-title" class="call-incoming-title">
				{groupTitle ? `Appel dans « ${groupTitle} »` : 'Appel entrant'}
			</p>
			<p id="call-incoming-text" class="call-incoming-text">
				{callerName} vous invite {kind}.
			</p>
			{error && (
				<p class="call-error" role="alert">
					{error}
				</p>
			)}
			<div class="call-incoming-actions">
				<button type="button" class="call-action is-decline" onClick={onDecline}>
					<HangUpIcon size={20} />
					Refuser
				</button>
				<button type="button" class="call-action is-accept" ref={acceptRef} onClick={onAccept}>
					<PhoneIcon size={20} />
					Accepter
				</button>
			</div>
		</div>
	);
}
