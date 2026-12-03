import { PhoneIcon, VideoIcon } from './icons';

interface Props {
	/** Aucune conversation ouverte, ou déjà en appel. */
	disabled: boolean;
	onAudio: () => void;
	onVideo: () => void;
}

/** Boutons « appel audio » et « appel vidéo » du bandeau de la conversation. */
export function CallButtons({ disabled, onAudio, onVideo }: Props) {
	return (
		<div class="call-buttons">
			<button type="button" class="call-button" aria-label="Lancer un appel audio" disabled={disabled} onClick={onAudio}>
				<PhoneIcon />
			</button>
			<button type="button" class="call-button" aria-label="Lancer un appel vidéo" disabled={disabled} onClick={onVideo}>
				<VideoIcon />
			</button>
		</div>
	);
}
