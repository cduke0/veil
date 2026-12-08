//! The Veil files built into this exe (see build.rs). Empty in dev builds.

static PAYLOAD: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/payload.bin"));

/// The packed payload, if this build has one.
pub fn embedded() -> Option<&'static [u8]> {
    (!PAYLOAD.is_empty()).then_some(PAYLOAD)
}
