import { PhoneIcon, VideoIcon } from './icons';

interface Props {
	/** Aucune conversation ouverte, conversation où l'on ne peut pas appeler, ou déjà en appel. */
	disabled: boolean;
	/** Explication affichée au survol quand les appels ne sont pas possibles dans cette conversation. */
	disabledReason?: string;
	onAudio: () => void;
	onVideo: () => void;
}

/** Boutons « appel audio » et « appel vidéo » du bandeau de la conversation. */
export function CallButtons({ disabled, disabledReason, onAudio, onVideo }: Props) {
	return (
		<div class="call-buttons" title={disabledReason}>
			<button type="button" class="call-button" aria-label="Lancer un appel audio" disabled={disabled} onClick={onAudio}>
				<PhoneIcon />
			</button>
			<button type="button" class="call-button" aria-label="Lancer un appel vidéo" disabled={disabled} onClick={onVideo}>
				<VideoIcon />
			</button>
		</div>
	);
}
