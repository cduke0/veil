//! veil-core: everything about *what* to hide, with no OS dependencies.
//!
//! - [`config`]: the user's settings (the IPC/config-file contract).
//! - [`category`]: what kinds of things Veil hides.
//! - [`detect`]: text detectors (emails, keys, cards, seed phrases, ...).
//! - [`apps`]: built-in knowledge of apps and sites.
//! - [`games`]: telling games apart, and where moving pictures are read less.
//! - [`links`]: always-hidden links (one page or part of a site).
//! - [`policy`]: candidates + rules -> regions to cover.
//! - [`private_link`]: links that carry tokens, codes or reset paths.
//! - [`safe_start`]: what private things are open right before a stream.
//! - [`compose`]: CPU reference compositor (blur / solid / pixelate / labels).
//!
//! Privacy invariant for this whole crate: matched text never escapes a
//! detector. Public outputs are rectangles and categories only, and `Debug`
//! impls must not print screen text or pixels.

pub mod apps;
pub mod category;
pub mod clock;
pub mod compose;
pub mod config;
pub mod detect;
pub mod frame;
pub mod games;
pub mod geometry;
pub mod links;
pub mod policy;
pub mod private_link;
pub mod safe_start;
pub mod scene;

pub use category::{Category, CategoryGroup};
pub use config::Config;
pub use geometry::Rect;
