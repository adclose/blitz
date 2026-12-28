//! Generated text that depends on the elements before it: counters and quotation marks. See
//! <https://drafts.csswg.org/css-lists-3/#auto-numbering>.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};

use blitz_traits::node_id::NodeId;
use markup5ever::local_name;
use style::Atom;
use style::properties::ComputedValues;
use style::values::computed::{Content, ContentItem};
use style::values::specified::box_::{DisplayInside, DisplayOutside};
use style::values::specified::list::Quotes;

use super::counter_style::CounterStyles;
use super::damage::ALL_DAMAGE;
use crate::BaseDocument;

/// The index of a pseudo-element in the styles of its element
const AFTER: usize = 0;
const BEFORE: usize = 1;

#[derive(Default)]
pub(crate) struct GeneratedText {
    /// Whether some stylesheet could use counters
    is_needed: AtomicBool,
    /// The text of pseudo-elements, by their index
    texts: HashMap<(NodeId, usize), String>,
}

impl GeneratedText {
    pub(crate) fn check_stylesheet(&self, css: &str) {
        if css.contains("counter") || css.contains("-quote") {
            self.is_needed.store(true, Ordering::Relaxed);
        }
    }

    pub(crate) fn require(&self) {
        self.is_needed.store(true, Ordering::Relaxed);
    }

    pub(crate) fn get(&self, element: NodeId, pseudo: usize) -> Option<&str> {
        self.texts.get(&(element, pseudo)).map(String::as_str)
    }
}

/// A counter, and the depth of the element that has created it
struct Counter {
    depth: usize,
    value: i64,
}

#[derive(Default)]
struct State {
    /// The innermost counters are last.
    counters: HashMap<Atom, Vec<Counter>>,
    quote_depth: usize,
    texts: HashMap<(NodeId, usize), String>,
}

impl State {
    fn create(&mut self, name: &Atom, depth: usize, value: i64) {
        let counters = self.counters.entry(name.clone()).or_default();
        // A sibling's counter is replaced.
        if counters.last().is_some_and(|last| last.depth >= depth) {
            counters.pop();
        }
        counters.push(Counter { depth, value });
    }

    fn change(&mut self, name: &Atom, depth: usize, change: impl Fn(i64) -> i64) {
        let last = self.counters.get_mut(name).and_then(|it| it.last_mut());
        match last {
            Some(counter) => counter.value = change(counter.value),
            None => self.create(name, depth, change(0)),
        }
    }

    fn apply(&mut self, style: &ComputedValues, depth: usize) {
        let counters = style.get_counters();
        for pair in counters.counter_reset.iter() {
            self.create(&pair.name.0, depth, i64::from(pair.value));
        }
        for pair in counters.counter_increment.iter() {
            self.change(&pair.name.0, depth, |value| {
                value.saturating_add(i64::from(pair.value))
            });
        }
        for pair in counters.counter_set.iter() {
            self.change(&pair.name.0, depth, |_| i64::from(pair.value));
        }
    }

    /// Ends the counters that children of the element at this depth have created.
    fn leave(&mut self, depth: usize) {
        for counters in self.counters.values_mut() {
            while counters.last().is_some_and(|last| last.depth > depth) {
                counters.pop();
            }
        }
    }

    fn add_pseudo(
        &mut self,
        styles: &CounterStyles,
        id: NodeId,
        pseudo: usize,
        style: &ComputedValues,
        depth: usize,
    ) {
        if style.get_box().display.outside() == DisplayOutside::None {
            return;
        }
        let Content::Items(content) = &style.get_counters().content else {
            return;
        };
        self.apply(style, depth);
        let mut text = String::new();
        let mut is_special = false;
        for item in &content.items[..content.alt_start] {
            is_special |= !matches!(item, ContentItem::String(_) | ContentItem::Image(_));
            match item {
                ContentItem::String(string) => text.push_str(string),
                ContentItem::Counter(name, counter_style) => {
                    let counters = self.counters.get(&name.0);
                    let last = counters.and_then(|counters| counters.last());
                    let value = last.map_or(0, |counter| counter.value);
                    text.push_str(&styles.text(counter_style, value));
                }
                ContentItem::Counters(name, separator, counter_style) => {
                    let counters = self.counters.get(&name.0).map_or(&[][..], |it| &it[..]);
                    if counters.is_empty() {
                        text.push_str(&styles.text(counter_style, 0));
                    }
                    for (index, counter) in counters.iter().enumerate() {
                        if index > 0 {
                            text.push_str(separator);
                        }
                        text.push_str(&styles.text(counter_style, counter.value));
                    }
                }
                ContentItem::OpenQuote => {
                    text.push_str(&quote(style, self.quote_depth, true));
                    self.quote_depth += 1;
                }
                ContentItem::CloseQuote => {
                    if let Some(depth) = self.quote_depth.checked_sub(1) {
                        self.quote_depth = depth;
                        text.push_str(&quote(style, depth, false));
                    }
                }
                ContentItem::NoOpenQuote => self.quote_depth += 1,
                ContentItem::NoCloseQuote => {
                    self.quote_depth = self.quote_depth.saturating_sub(1);
                }
                _ => {}
            }
        }
        if is_special {
            self.texts.insert((id, pseudo), text);
        }
        self.leave(depth);
    }
}

fn quote(style: &ComputedValues, depth: usize, is_opening: bool) -> String {
    match &style.get_list().quotes {
        Quotes::QuoteList(list) => {
            let Some(pair) = list.0.get(depth.min(list.0.len().saturating_sub(1))) else {
                return String::new();
            };
            let quote = if is_opening {
                &pair.opening
            } else {
                &pair.closing
            };
            quote.to_string()
        }
        Quotes::Auto | Quotes::MatchParent => {
            let language = style.get_font()._x_lang.0.to_ascii_lowercase();
            let language = language.split('-').next().unwrap_or_default();
            // Those for the outermost quotation and for all in it
            let quotes = match language {
                "de" | "cs" | "sk" | "sl" | "lt" | "is" => ["„", "“", "‚", "‘"],
                "fr" | "it" | "es" | "pt" | "el" | "no" | "nb" | "nn" => ["«", "»", "“", "”"],
                "ru" | "uk" | "be" => ["«", "»", "„", "“"],
                "pl" | "hu" | "ro" | "hr" => ["„", "”", "«", "»"],
                "sv" | "fi" => ["”", "”", "’", "’"],
                "da" => ["“", "”", "‘", "’"],
                "ja" => ["「", "」", "『", "』"],
                "zh" | "ko" | "en" | "" => ["“", "”", "‘", "’"],
                _ => ["“", "”", "‘", "’"],
            };
            quotes[usize::from(depth > 0) * 2 + usize::from(!is_opening)].to_owned()
        }
    }
}

impl BaseDocument {
    /// Computes the text of all pseudo-elements with counters or quotation marks.
    pub(crate) fn update_generated_text(&mut self, root: NodeId) {
        let is_needed = &self.generated_text.is_needed;
        if !is_needed.load(Ordering::Relaxed) || !self.nodes[root].has_damaged_descendants() {
            return;
        }
        let guard = self.guard.read();
        let styles = CounterStyles {
            stylist: self.custom_counter_stylist(),
            guard: &guard,
        };
        let mut state = State::default();
        // Elements to enter, and those to leave again
        let mut stack = vec![(root, 0, true)];
        while let Some((id, depth, is_entered)) = stack.pop() {
            let node = &self.nodes[id];
            let Some(data) = node.try_stylo_element_data().and_then(|data| data.get()) else {
                continue;
            };
            let Some(style) = data.styles.primary.as_ref() else {
                continue;
            };
            let pseudos = data.styles.pseudos.as_array();
            if !is_entered {
                if let Some(after) = &pseudos[AFTER] {
                    state.add_pseudo(&styles, id, AFTER, after, depth + 1);
                }
                // `display: contents` elements, like slots, don't limit counters to their children.
                if style.get_box().display.inside() != DisplayInside::Contents {
                    state.leave(depth);
                }
                continue;
            }
            let display = style.get_box().display;
            if display.is_none() {
                continue;
            }
            state.apply(style, depth);
            if let Some(before) = &pseudos[BEFORE] {
                state.add_pseudo(&styles, id, BEFORE, before, depth + 1);
            }
            stack.push((id, depth, false));
            let is_closed = node.is_closed_details();
            let child_depth = depth + usize::from(display.inside() != DisplayInside::Contents);
            for &child in node.flat_children().iter().rev() {
                let child_node = &self.nodes[child];
                let is_hidden = is_closed
                    && !child_node
                        .data
                        .is_element_with_tag_name(&local_name!("summary"));
                if child_node.is_element() && !is_hidden {
                    stack.push((child, child_depth, true));
                }
            }
        }

        let old = std::mem::replace(&mut self.generated_text.texts, state.texts);
        let new = &self.generated_text.texts;
        let changed: Vec<NodeId> = new
            .iter()
            .filter(|(key, text)| old.get(key) != Some(text))
            .map(|(key, _)| key.0)
            .collect();
        for id in changed {
            self.nodes[id].insert_damage(ALL_DAMAGE);
        }
    }
}
