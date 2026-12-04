//! WebRTC signaling payloads relayed between the two participants of a call.
//!
//! SDP descriptions and ICE candidates can reveal network addresses. They are
//! only held in memory while being relayed (and travel through Redis Pub/Sub,
//! which keeps nothing), are never written to PostgreSQL, and are redacted from
//! `Debug` output so that no log line can contain them.

use serde::{Deserialize, Serialize};

/// Largest accepted SDP description, in bytes.
///
/// Chrome's audio+video offer measures about 5.7 KB (6.2 KB once host
/// candidates are embedded); the limit leaves room for Firefox, extra
/// candidates and future simulcast while still bounding relayed frames.
pub(crate) const SDP_MAX_BYTES: usize = 32 * 1024;
/// Largest accepted ICE candidate line, in bytes (real candidates are ~150 B).
pub(crate) const CANDIDATE_MAX_BYTES: usize = 1024;
/// Largest accepted media identifier (`sdpMid`).
pub(crate) const SDP_MID_MAX_BYTES: usize = 64;

/// SDP or ICE text inside a WebSocket frame, hidden from `Debug` output.
#[derive(Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(transparent)]
pub(crate) struct SensitiveText(pub(crate) String);

impl std::fmt::Debug for SensitiveText {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("<redacted>")
    }
}

/// One signaling message relayed to the other participant.
#[derive(Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum WebRtcSignal {
    /// Session description offer.
    Offer { sdp: String },
    /// Session description answer.
    Answer { sdp: String },
    /// Trickled ICE candidate; an empty candidate marks the end of gathering.
    IceCandidate {
        candidate: String,
        sdp_mid: Option<String>,
        sdp_mline_index: Option<u16>,
    },
}

/// Why a signaling payload was refused before being relayed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SignalRejection {
    /// A required field is empty.
    Empty,
    /// A field exceeds its size limit.
    TooLarge,
}

impl WebRtcSignal {
    /// Check sizes before any database access or relay.
    pub(crate) fn validate(&self) -> Result<(), SignalRejection> {
        match self {
            Self::Offer { sdp } | Self::Answer { sdp } => {
                if sdp.trim().is_empty() {
                    Err(SignalRejection::Empty)
                } else if sdp.len() > SDP_MAX_BYTES {
                    Err(SignalRejection::TooLarge)
                } else {
                    Ok(())
                }
            }
            Self::IceCandidate {
                candidate, sdp_mid, ..
            } => {
                if candidate.len() > CANDIDATE_MAX_BYTES
                    || sdp_mid
                        .as_ref()
                        .is_some_and(|mid| mid.len() > SDP_MID_MAX_BYTES)
                {
                    Err(SignalRejection::TooLarge)
                } else {
                    Ok(())
                }
            }
        }
    }
}

impl std::fmt::Debug for WebRtcSignal {
    /// Print only the signal kind: SDP and candidates must never reach logs.
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let kind = match self {
            Self::Offer { .. } => "offer",
            Self::Answer { .. } => "answer",
            Self::IceCandidate { .. } => "ice-candidate",
        };
        write!(formatter, "WebRtcSignal({kind}, <redacted>)")
    }
}

#[cfg(test)]
mod tests {
    use super::{CANDIDATE_MAX_BYTES, SDP_MAX_BYTES, SignalRejection, WebRtcSignal};
    use rstest::rstest;

    fn candidate(value: &str) -> WebRtcSignal {
        WebRtcSignal::IceCandidate {
            candidate: value.to_owned(),
            sdp_mid: Some("0".to_owned()),
            sdp_mline_index: Some(0),
        }
    }

    #[rstest]
    #[case(WebRtcSignal::Offer { sdp: "v=0\r\n".to_owned() }, Ok(()))]
    #[case(WebRtcSignal::Answer { sdp: " ".to_owned() }, Err(SignalRejection::Empty))]
    #[case(WebRtcSignal::Offer { sdp: "a".repeat(SDP_MAX_BYTES) }, Ok(()))]
    #[case(WebRtcSignal::Offer { sdp: "a".repeat(SDP_MAX_BYTES + 1) }, Err(SignalRejection::TooLarge))]
    #[case(candidate(""), Ok(()))]
    #[case(candidate(&"c".repeat(CANDIDATE_MAX_BYTES)), Ok(()))]
    #[case(candidate(&"c".repeat(CANDIDATE_MAX_BYTES + 1)), Err(SignalRejection::TooLarge))]
    fn enforces_signal_size_limits(
        #[case] signal: WebRtcSignal,
        #[case] expected: Result<(), SignalRejection>,
    ) {
        assert_eq!(signal.validate(), expected);
    }

    #[rstest]
    fn accepts_a_real_chrome_audio_video_offer_size() {
        // Size measured from Chrome 156 with one audio and one video transceiver.
        let offer = WebRtcSignal::Offer {
            sdp: "x".repeat(6_230),
        };

        assert_eq!(offer.validate(), Ok(()));
    }

    #[rstest]
    fn debug_output_never_contains_sdp_or_candidates() {
        let offer = WebRtcSignal::Offer {
            sdp: "c=IN IP4 192.0.2.10".to_owned(),
        };
        let ice = candidate("candidate:1 1 udp 2122260223 192.0.2.10 54400 typ host");

        let printed = format!("{offer:?} {ice:?}");

        assert!(!printed.contains("192.0.2.10"));
        assert!(printed.contains("redacted"));
    }
}
