//! The session state machine.
//!
//! ```text
//!            practice.set(on)            session.start
//!   idle ─────────────────────► practice ───────────────┐
//!    ▲ ◄───────────────────────    │                     ▼
//!    │      practice.set(off)      └──session.start──► starting ──ok──► live ⇄ (panic, paused)
//!    │                                                   │  ▲            │   └─session.start (switch source)
//!    │◄──────────────────────── start failed ────────────┘  └────────────┘
//!    │                                                                   │ session.stop
//!    └────────────────────────────── stopping ◄──────────────────────────┘
//! ```
//!
//! Panic and pause are flags on top of `live` (and `practice`, so they can be
//! tried out). `starting` and `stopping` are short: the engine holds its state
//! lock across them, so other calls see them only through status events.

use veil_capture::CaptureTarget;
use veil_core::Rect;
use veil_core::policy::SpotlightTarget;
use veil_core::scene::WindowId;
use veil_protocol::{EngineState, ErrorCode, StreamKind};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Phase {
    #[default]
    Idle,
    Practice,
    Starting,
    Live,
    Stopping,
}

impl Phase {
    pub fn engine_state(self) -> EngineState {
        match self {
            Phase::Idle => EngineState::Idle,
            Phase::Practice => EngineState::Practice,
            Phase::Starting => EngineState::Starting,
            Phase::Live => EngineState::Live,
            Phase::Stopping => EngineState::Stopping,
        }
    }

    /// Capturing the real source (live, starting or practising).
    pub fn capturing(self) -> bool {
        matches!(self, Phase::Practice | Phase::Starting | Phase::Live)
    }

    /// A stream session exists (Discord Go Live or a standalone share).
    pub fn streaming(self) -> bool {
        matches!(self, Phase::Starting | Phase::Live)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Transition {
    Start,
    StartOk,
    StartFailed,
    Stop,
    StopDone,
    PracticeOn,
    PracticeOff,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rejected {
    pub code: ErrorCode,
    pub message: &'static str,
}

const fn rejected(code: ErrorCode, message: &'static str) -> Rejected {
    Rejected { code, message }
}

/// The transition table. Everything not listed is rejected.
pub fn next(from: Phase, t: Transition) -> Result<Phase, Rejected> {
    use Phase::*;
    use Transition::*;
    match (from, t) {
        // Live + Start = switch source; practice hands over to the stream.
        (Idle | Practice | Live, Start) => Ok(Starting),
        (Starting, StartOk) => Ok(Live),
        (Starting, StartFailed) => Ok(Idle),
        (Starting | Live, Stop) => Ok(Stopping),
        (Stopping, StopDone) => Ok(Idle),
        (Idle | Practice, PracticeOn) => Ok(Practice),
        (Practice | Idle, PracticeOff) => Ok(Idle),
        (Idle | Practice, Stop) => Err(rejected(
            ErrorCode::NoSession,
            "no protected stream is running",
        )),
        (Starting | Live, PracticeOn) => Err(rejected(
            ErrorCode::NotReady,
            "a protected stream is running; stop it before practising",
        )),
        (Starting | Live, PracticeOff) => Ok(from),
        (Starting, Start) => Err(rejected(
            ErrorCode::NotReady,
            "a stream is already starting",
        )),
        (Stopping, _) => Err(rejected(ErrorCode::NotReady, "the stream is stopping")),
        (_, StartOk | StartFailed | StopDone) => Err(rejected(
            ErrorCode::Internal,
            "session state changed unexpectedly",
        )),
    }
}

/// Everything about the current session.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Session {
    pub phase: Phase,
    /// Set while a stream session exists (not in practice).
    pub id: Option<String>,
    pub kind: Option<StreamKind>,
    pub target: Option<CaptureTarget>,
    pub shared_window: Option<WindowId>,
    /// Desktop rect being captured.
    pub scope: Option<Rect>,
    pub panic: bool,
    pub paused: bool,
    pub started_ms: u64,
    /// Protection is off until this engine-clock time
    /// (`control.protectionOff`); it ends with the session.
    pub protection_off_until: Option<u64>,
    /// Only this window or area shows (`control.spotlight`).
    pub spotlight: Option<SpotState>,
}

/// A spotlight and how its window has been moving.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SpotState {
    pub target: SpotlightTarget,
    /// The spotlit window's rect at the last evaluation.
    pub last_rect: Option<Rect>,
    /// Its rect before it last moved or resized, while it settles.
    pub settling_from: Option<Rect>,
    /// Engine clock when it last moved.
    pub moved_ms: u64,
}

impl SpotState {
    pub fn new(target: SpotlightTarget) -> Self {
        Self {
            target,
            last_rect: None,
            settling_from: None,
            moved_ms: 0,
        }
    }
}

impl Session {
    pub fn apply(&mut self, t: Transition) -> Result<Phase, Rejected> {
        let p = next(self.phase, t)?;
        self.phase = p;
        Ok(p)
    }

    /// Back to idle, forgetting everything session-specific.
    pub fn reset(&mut self) {
        *self = Session::default();
    }
}

/// New random session id.
pub fn new_session_id() -> String {
    crate::random_hex(8)
}

#[cfg(test)]
mod tests {
    use super::*;
    use Phase::*;
    use Transition::*;

    const PHASES: [Phase; 5] = [Idle, Practice, Starting, Live, Stopping];
    const TRANSITIONS: [Transition; 7] = [
        Start,
        StartOk,
        StartFailed,
        Stop,
        StopDone,
        PracticeOn,
        PracticeOff,
    ];

    #[test]
    fn allowed_transitions() {
        assert_eq!(next(Idle, Start), Ok(Starting));
        assert_eq!(next(Practice, Start), Ok(Starting));
        assert_eq!(next(Live, Start), Ok(Starting));
        assert_eq!(next(Starting, StartOk), Ok(Live));
        assert_eq!(next(Starting, StartFailed), Ok(Idle));
        assert_eq!(next(Live, Stop), Ok(Stopping));
        assert_eq!(next(Starting, Stop), Ok(Stopping));
        assert_eq!(next(Stopping, StopDone), Ok(Idle));
        assert_eq!(next(Idle, PracticeOn), Ok(Practice));
        assert_eq!(next(Practice, PracticeOn), Ok(Practice));
        assert_eq!(next(Practice, PracticeOff), Ok(Idle));
        assert_eq!(next(Idle, PracticeOff), Ok(Idle));
        assert_eq!(next(Live, PracticeOff), Ok(Live));
    }

    #[test]
    fn rejected_transitions_have_the_right_codes() {
        assert_eq!(next(Idle, Stop).unwrap_err().code, ErrorCode::NoSession);
        assert_eq!(next(Practice, Stop).unwrap_err().code, ErrorCode::NoSession);
        assert_eq!(
            next(Live, PracticeOn).unwrap_err().code,
            ErrorCode::NotReady
        );
        assert_eq!(next(Stopping, Start).unwrap_err().code, ErrorCode::NotReady);
        assert_eq!(next(Starting, Start).unwrap_err().code, ErrorCode::NotReady);
        assert_eq!(next(Idle, StartOk).unwrap_err().code, ErrorCode::Internal);
        assert_eq!(next(Live, StopDone).unwrap_err().code, ErrorCode::Internal);
    }

    #[test]
    fn every_pair_is_decided_and_stopping_only_leaves_via_stop_done() {
        for p in PHASES {
            for t in TRANSITIONS {
                let r = next(p, t);
                if p == Stopping {
                    assert_eq!(r.is_ok(), t == StopDone, "{p:?} {t:?}");
                }
            }
        }
    }

    #[test]
    fn full_lifecycle() {
        let mut s = Session::default();
        s.apply(PracticeOn).unwrap();
        assert!(s.phase.capturing() && !s.phase.streaming());
        s.apply(Start).unwrap();
        assert_eq!(s.phase.engine_state(), EngineState::Starting);
        s.apply(StartOk).unwrap();
        assert!(s.phase.streaming());
        s.apply(Start).unwrap(); // source switch
        s.apply(StartOk).unwrap();
        s.apply(Stop).unwrap();
        assert!(!s.phase.capturing());
        s.apply(StopDone).unwrap();
        assert_eq!(s.phase, Idle);
    }

    #[test]
    fn session_ids_are_random_hex() {
        let a = new_session_id();
        assert_eq!(a.len(), 16);
        assert_ne!(a, new_session_id());
    }
}
