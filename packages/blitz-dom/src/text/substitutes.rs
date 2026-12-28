//! Fonts that are as wide as the ones that most pages ask for
//!
//! Systems other than Windows and macOS usually don't have the fonts that pages name, but have
//! others with the same metrics. Browsers use them, so that the lines break in the same places.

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
