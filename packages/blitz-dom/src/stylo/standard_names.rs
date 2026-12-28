//! Names that only other browsers have for something

use std::borrow::Cow;

/// The parts of form controls have different names in each browser. Stylo knows those of the
/// standard. There is none for the track of a `<progress>`, which gets that of a slider.
const NAMES: &[(&str, &str)] = &[
    ("::-webkit-slider-thumb", "::slider-thumb"),
    ("::-moz-range-thumb", "::slider-thumb"),
    ("::-webkit-slider-runnable-track", "::slider-track"),
    ("::-moz-range-track", "::slider-track"),
    ("::-moz-range-progress", "::slider-fill"),
    ("::-webkit-progress-value", "::-moz-progress-bar"),
    ("::-webkit-progress-bar", "::slider-track"),
    ("::-webkit-input-placeholder", "::placeholder"),
    ("::-moz-placeholder", "::placeholder"),
    ("::-webkit-file-upload-button", "::file-selector-button"),
];

/// Replaces names in a stylesheet by those that Stylo knows.
pub(crate) fn with_standard_names(css: &str) -> Cow<'_, str> {
    let mut css = Cow::Borrowed(css);
    if css.contains("::-") {
        for (name, standard) in NAMES {
            if css.contains(name) {
                css = Cow::Owned(css.replace(name, standard));
            }
        }
    }
    // Stylo only has the standard property outside of Firefox. The old one needs a kind of box
    // that isn't supported either, so only what usually goes together counts.
    if css.contains("-webkit-line-clamp") && css.contains("-webkit-box") {
        css = Cow::Owned(css.replace("-webkit-line-clamp", "line-clamp"));
    }
    css
}

#[cfg(test)]
mod tests {
    use super::with_standard_names;
    use std::borrow::Cow;

    #[test]
    fn parts_get_the_standard_names() {
        let css = "a::-webkit-slider-thumb{} b::-moz-range-track{}";
        assert_eq!(
            with_standard_names(css),
            "a::slider-thumb{} b::slider-track{}"
        );
        let css = "a{-webkit-line-clamp:2;display:-webkit-box}";
        assert_eq!(
            with_standard_names(css),
            "a{line-clamp:2;display:-webkit-box}"
        );
        for css in ["a::before{}", "a{-webkit-line-clamp:2}"] {
            assert!(matches!(with_standard_names(css), Cow::Borrowed(_)));
        }
    }
}
