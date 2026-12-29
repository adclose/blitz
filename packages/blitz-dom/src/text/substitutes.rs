//! Fonts that are as wide as the ones that most pages ask for
//!
//! Systems other than Windows and macOS usually don't have the fonts that pages name, but have
//! others with the same metrics. Browsers use them, so that the lines break in the same places.

use std::sync::OnceLock;

use parley::fontique::{FallbackKey, Script};
use parley::{FontContext, GenericFamily};

const ARIAL: &[&str] = &["Liberation Sans", "Arimo"];
const TIMES: &[&str] = &["Liberation Serif", "Tinos"];
const COURIER: &[&str] = &["Liberation Mono", "Cousine"];

/// The families to use if there is none with this name
pub(crate) fn substitutes(family: &str) -> &'static [&'static str] {
    if cfg!(any(target_os = "windows", target_vendor = "apple")) {
        return &[];
    }
    const SUBSTITUTES: &[(&str, &[&str])] = &[
        ("arial", ARIAL),
        ("helvetica", ARIAL),
        ("times new roman", TIMES),
        ("times", TIMES),
        ("courier new", COURIER),
        ("courier", COURIER),
        ("arial narrow", &["Liberation Sans Narrow"]),
        ("calibri", &["Carlito"]),
        ("cambria", &["Caladea"]),
        ("georgia", &["Gelasio"]),
    ];
    SUBSTITUTES
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case(family))
        .map_or(&[], |(_, substitutes)| substitutes)
}

/// Uses the same fonts as other browsers for `serif` and `sans-serif`: "Times New Roman" and
/// "Arial", or those that replace them. The system can have other ones as its default.
pub fn use_browser_default_fonts(font_ctx: &mut FontContext) {
    if cfg!(any(target_os = "windows", target_vendor = "apple")) {
        return;
    }
    let collection = &mut font_ctx.collection;
    for (generic, name) in [
        (GenericFamily::Serif, "Times New Roman"),
        (GenericFamily::SansSerif, "Arial"),
    ] {
        let names = std::iter::once(&name).chain(substitutes(name));
        let mut ids: Vec<_> = names
            .filter_map(|name| collection.family_id(name))
            .collect();
        for id in collection.generic_families(generic) {
            if !ids.contains(&id) {
                ids.push(id);
            }
        }
        collection.set_generic_families(generic, ids.into_iter());
    }
    prefer_color_emoji(font_ctx);
}

/// The first font of each generic family, once [`use_browser_default_fonts`] has chosen them
static GENERIC_FONTS: OnceLock<Vec<(GenericFamily, String)>> = OnceLock::new();

/// The only font to use for a generic family. The others are fallbacks.
pub(crate) fn generic_font(generic: GenericFamily) -> Option<&'static str> {
    let fonts = GENERIC_FONTS.get()?;
    let font = fonts.iter().find(|(family, _)| *family == generic);
    font.map(|(_, name)| name.as_str())
}

/// Systems have many fonts for each generic family, and some of them have emoji without colors.
/// So only the first one is used before the font for emoji. The others still have the characters
/// that no other font has.
fn prefer_color_emoji(font_ctx: &mut FontContext) {
    const SCRIPTS: [&[u8; 4]; 5] = [b"Latn", b"Zyyy", b"Zinh", b"Grek", b"Cyrl"];

    let collection = &mut font_ctx.collection;
    let mut fonts = Vec::new();
    let mut others = Vec::new();
    for generic in [
        GenericFamily::SansSerif,
        GenericFamily::Serif,
        GenericFamily::Monospace,
        GenericFamily::SystemUi,
    ] {
        let ids: Vec<_> = collection.generic_families(generic).collect();
        let Some((first, rest)) = ids.split_first() else {
            continue;
        };
        if let Some(name) = collection.family_name(*first) {
            fonts.push((generic, name.to_owned()));
        }
        for id in rest {
            if !others.contains(id) {
                others.push(*id);
            }
        }
    }
    let _ = GENERIC_FONTS.set(fonts);
    for script in SCRIPTS {
        let key = FallbackKey::new(Script::from_bytes(*script), None);
        let mut ids: Vec<_> = collection.fallback_families(key).collect();
        ids.extend(others.iter().copied());
        collection.set_fallbacks(key, ids.into_iter());
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::substitutes;

    #[test]
    fn only_known_families_are_replaced() {
        assert_eq!(substitutes("Arial")[0], "Liberation Sans");
        assert_eq!(substitutes("TIMES")[0], "Liberation Serif");
        assert!(substitutes("Inter").is_empty());
    }
}
