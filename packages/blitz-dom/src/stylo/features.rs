//! What the stylesheets of a document could use that takes extra work

use std::borrow::Cow;
use std::sync::atomic::{AtomicBool, Ordering};

use super::standard_names::with_standard_names;

/// Set for good once a stylesheet mentions something. Stylesheets are parsed on other threads,
/// too.
#[derive(Default)]
pub(crate) struct StyleFeatures {
    /// Counters and quotation marks in generated text
    pub(crate) generated_text: Flag,
    /// Container queries and units
    pub(crate) containers: Flag,
    pub(crate) first_letter: Flag,
    pub(crate) first_line: Flag,
    pub(crate) counter_styles: Flag,
    /// `:has()`
    pub(crate) has_selectors: Flag,
    /// Whether `@counter-style` rules may have been added since the last layout
    pub(crate) new_counter_styles: Flag,
}

#[derive(Default)]
pub(crate) struct Flag(AtomicBool);

impl Flag {
    pub(crate) fn get(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }

    pub(crate) fn set(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    /// Returns whether it was set, and clears it.
    pub(crate) fn take(&self) -> bool {
        self.0.swap(false, Ordering::Relaxed)
    }
}

impl StyleFeatures {
    /// Has to be called for all CSS that a document gets, before it's parsed.
    pub(crate) fn prepare<'a>(&self, css: &'a str) -> Cow<'a, str> {
        let css = with_standard_names(css);
        self.check(&css);
        css
    }

    pub(crate) fn check(&self, css: &str) {
        const UNITS: [&str; 6] = ["cqw", "cqh", "cqi", "cqb", "cqmin", "cqmax"];
        if css.contains("counter") || css.contains("-quote") {
            self.generated_text.set();
        }
        if css.contains("@container") || UNITS.iter().any(|unit| css.contains(unit)) {
            self.containers.set();
        }
        if css.contains("@counter-style") {
            self.counter_styles.set();
            self.new_counter_styles.set();
        }
        if css.contains(":has(") {
            self.has_selectors.set();
        }
        if css.contains("first-line") {
            self.first_line.set();
        }
        if css.contains("first-letter") {
            self.first_letter.set();
        }
    }
}
