//! Text layout, text editing and fonts.
//!
//! - [`FontFaceOverrides`] and [`FaceDescriptors`]: an `@font-face` rule's family name and
//!   descriptors, which a backend registers a web font by, in [`parlance`]'s font value types.

mod fonts;
mod substitutes;

pub use parlance;

pub use fonts::{FaceDescriptors, FontFaceOverrides};
pub use substitutes::use_browser_default_fonts;
pub(crate) use substitutes::{generic_font, substitutes};

pub(crate) mod parley;
#[cfg(feature = "svg")]
pub(crate) mod svg_fonts;
