import { useEffect, useRef, useState } from 'preact/hooks';
import { ExpandIcon, HangUpIcon, MicIcon, MinimizeIcon, VideoIcon } from './icons';
import type { CallController } from './useCall';
import type { CallQualityStats, PeerInfo } from './types';

interface Props {
	call: CallController;
	title: string;
	nameOf: (userId: string) => string;
}

const STATUS_LABEL = {
	connecting: 'Connexion…',
	connected: 'Connecté',
	reconnecting: 'Reconnexion…',
} as const;

function formatDuration(ms: number): string {
	const total = Math.max(0, Math.floor(ms / 1000));
	const minutes = Math.floor(total / 60);
	const seconds = total % 60;
	return `${String(minutes).padStart(2, '0')}:${String(seconds).padStart(2, '0')}`;
}

/** Attache un flux à un élément vidéo (un élément vidéo lit aussi le son d'un flux audio seul). */
function useStream(stream: MediaStream | null) {
	const ref = useRef<HTMLVideoElement>(null);
	useEffect(() => {
		const element = ref.current;
		if (element && element.srcObject !== stream) element.srcObject = stream;
	}, [stream]);
	return ref;
}

function RemoteTile({ peer, name }: { peer: PeerInfo; name: string }) {
	const ref = useStream(peer.stream);
	const hasVideo = (peer.stream?.getVideoTracks().length ?? 0) > 0;
	const stateText =
		peer.state === 'connected' ? '' : peer.state === 'reconnecting' ? 'Reconnexion…' : peer.state === 'failed' ? 'Connexion perdue' : 'Connexion…';
	return (
		<div class={`call-tile${hasVideo ? ' has-video' : ''}`}>
			<video ref={ref} autoPlay playsInline class="call-video" />
			{!hasVideo && (
				<span class="call-avatar" aria-hidden="true">
					{name.trim().charAt(0).toUpperCase()}
				</span>
			)}
			<span class="call-tile-name">
				{name}
				{stateText && <span class="call-tile-state"> · {stateText}</span>}
			</span>
		</div>
	);
}

function SelfView({ stream, camOn, hasCamera }: { stream: MediaStream | null; camOn: boolean; hasCamera: boolean }) {
	const ref = useStream(stream);
	const showVideo = hasCamera && camOn;
	return (
		<div class={`call-self${showVideo ? ' has-video' : ''}`}>
			{/* Aperçu local toujours muet : on ne doit pas s'entendre soi-même. */}
			<video ref={ref} autoPlay playsInline muted class="call-video is-mirrored" aria-label="Votre caméra" />
			{!showVideo && <span class="call-self-label">{hasCamera ? 'Caméra coupée' : 'Audio seul'}</span>}
		</div>
	);
}

type QualityLevel = 'good' | 'fair' | 'poor' | 'measuring';

/** Assigns a simple signal level from the most useful live network measurements. */
function qualityLevel(stats: CallQualityStats | null): QualityLevel {
	if (!stats || (stats.rttMs === null && stats.packetLossPercent === null)) return 'measuring';
	if ((stats.rttMs ?? 0) >= 300 || (stats.packetLossPercent ?? 0) >= 5) return 'poor';
	if ((stats.rttMs ?? 0) >= 150 || (stats.packetLossPercent ?? 0) >= 2) return 'fair';
	return 'good';
}

function formatMetric(value: number | null, digits = 0): string {
	return value === null ? '—' : value.toFixed(digits);
}

/** Compact quality badge with an expandable live metrics panel. */
function QualityIndicator({ stats }: { stats: CallQualityStats | null }) {
	const [expanded, setExpanded] = useState(false);
	const level = qualityLevel(stats);
	const label = level === 'measuring' ? 'Measuring connection quality' : `Connection quality: ${level}`;
	const connection = stats?.connectionType === 'relay' ? 'TURN relay' : stats?.connectionType === 'unknown' ? 'Unknown' : `P2P (${stats?.connectionType})`;

	return (
		<div class="call-quality">
			<button
				type="button"
				class={`call-quality-button is-${level}`}
				aria-expanded={expanded}
				aria-controls="call-quality-details"
				aria-label={`${label}. ${expanded ? 'Hide' : 'Show'} call statistics`}
				title={label}
				onClick={() => setExpanded(!expanded)}
			>
				<span class="call-quality-bars" aria-hidden="true"><i /><i /><i /></span>
				<span>{level === 'measuring' ? 'Measuring…' : level[0].toUpperCase() + level.slice(1)}</span>
			</button>
			{expanded && (
				<section class="call-quality-details" id="call-quality-details" aria-label="Call statistics" aria-live="polite">
					<h3>Call stats</h3>
					<dl>
						<div><dt>Round-trip time</dt><dd>{formatMetric(stats?.rttMs ?? null)} ms</dd></div>
						<div><dt>Packet loss</dt><dd>{formatMetric(stats?.packetLossPercent ?? null, 1)}%</dd></div>
						<div><dt>Jitter</dt><dd>{formatMetric(stats?.jitterMs ?? null, 1)} ms</dd></div>
						<div><dt>Inbound bitrate</dt><dd>{formatMetric(stats?.inboundBitrateKbps ?? null)} kbps</dd></div>
						<div><dt>Outbound bitrate</dt><dd>{formatMetric(stats?.outboundBitrateKbps ?? null)} kbps</dd></div>
						<div><dt>Video</dt><dd>{stats?.videoResolution ? `${stats.videoResolution}${stats.videoFps === null ? '' : ` @ ${formatMetric(stats.videoFps)} fps`}` : '—'}</dd></div>
						<div><dt>Connection</dt><dd>{connection}</dd></div>
					</dl>
				</section>
			)}
		</div>
	);
}

/** Vue d'appel : participants, aperçu local, statut et commandes. Réductible en petite barre. */
export function CallView({ call, title, nameOf }: Props) {
	const { state } = call;
	const [minimized, setMinimized] = useState(false);
	const [now, setNow] = useState(Date.now());
	const controlsRef = useRef<HTMLButtonElement>(null);
	const hasCamera = (state.localStream?.getVideoTracks().length ?? 0) > 0;

	// Durée : mise à jour chaque seconde seulement quand la conversation a commencé.
	useEffect(() => {
		if (!state.startedAt) return;
		const timer = setInterval(() => setNow(Date.now()), 1000);
		return () => clearInterval(timer);
	}, [state.startedAt]);

	// Au premier affichage, le focus va sur la barre de commandes.
	useEffect(() => {
		controlsRef.current?.focus();
	}, []);

	const ringing = state.phase === 'outgoing' || state.phase === 'starting';
	const statusText = ringing
		? state.phase === 'starting'
			? 'Préparation…'
			: 'Appel en cours…'
		: STATUS_LABEL[state.status];
	const duration = state.startedAt ? ` · ${formatDuration(now - state.startedAt)}` : '';

	const controls = (
		<div class="call-controls" role="group" aria-label="Commandes de l'appel">
			<button
				type="button"
				class={`call-control${state.micOn ? '' : ' is-off'}`}
				ref={controlsRef}
				aria-pressed={!state.micOn}
				aria-label={state.micOn ? 'Couper le micro' : 'Activer le micro'}
				onClick={call.toggleMic}
			>
				<MicIcon off={!state.micOn} />
			</button>
			{hasCamera && (
				<button
					type="button"
					class={`call-control${state.camOn ? '' : ' is-off'}`}
					aria-pressed={!state.camOn}
					aria-label={state.camOn ? 'Désactiver la caméra' : 'Activer la caméra'}
					onClick={call.toggleCamera}
				>
					<VideoIcon off={!state.camOn} />
				</button>
			)}
			<button type="button" class="call-control is-hangup" aria-label="Raccrocher" onClick={call.hangup}>
				<HangUpIcon />
			</button>
		</div>
	);

	if (minimized) {
		return (
			<div class="call-mini" role="region" aria-label="Appel en cours">
				<div class="call-mini-info">
					<span class="call-mini-title">{title}</span>
					<span class="call-mini-status">
						{statusText}
						{duration}
					</span>
				</div>
				<QualityIndicator stats={state.callStats} />
				{controls}
				<button type="button" class="call-icon-button" aria-label="Agrandir l'appel" onClick={() => setMinimized(false)}>
					<ExpandIcon />
				</button>
				{/* Le son des participants continue pendant que la vue est réduite. */}
				<div class="call-audio-only" aria-hidden="true">
					{state.peers.map((peer) => (
						<RemoteAudio key={peer.userId} stream={peer.stream} />
					))}
				</div>
			</div>
		);
	}

	return (
		<div
			class="call-overlay"
			role="dialog"
			aria-label={`Appel : ${title}`}
			onKeyDown={(event) => {
				if (event.key === 'Escape') setMinimized(true);
			}}
		>
			<div class="call-panel">
				<header class="call-header">
					<div>
						<h2 class="call-title">{title}</h2>
						<p class="call-status" role="status">
							{statusText}
							{duration}
						</p>
					</div>
					<QualityIndicator stats={state.callStats} />
					<button type="button" class="call-icon-button" aria-label="Réduire l'appel (Échap)" onClick={() => setMinimized(true)}>
						<MinimizeIcon />
					</button>
				</header>

				<div class={`call-grid is-${Math.min(Math.max(state.peers.length, 1), 4)}`}>
					{state.peers.length === 0 && <p class="call-waiting">En attente de réponse…</p>}
					{state.peers.map((peer) => (
						<RemoteTile key={peer.userId} peer={peer} name={nameOf(peer.userId)} />
					))}
				</div>

				<SelfView stream={state.localStream} camOn={state.camOn} hasCamera={hasCamera} />
				{controls}
			</div>
		</div>
	);
}

function RemoteAudio({ stream }: { stream: MediaStream | null }) {
	const ref = useStream(stream);
	return <video ref={ref} autoPlay playsInline />;
}
