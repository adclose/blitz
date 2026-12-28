//! Text of counters, in the predefined styles of <https://drafts.csswg.org/css-counter-styles-3/>

use style::Atom;
use style::counter_style::{
    CounterBound, CounterRanges, CounterStyle, CounterStyleRule, Negative, Pad, Symbol,
    SymbolsType, System,
};
use style::shared_lock::SharedRwLockReadGuard;
use style::stylist::Stylist;

type Additive = &'static [(u32, &'static str)];

const ROMAN: Additive = &[
    (1000, "m"),
    (900, "cm"),
    (500, "d"),
    (400, "cd"),
    (100, "c"),
    (90, "xc"),
    (50, "l"),
    (40, "xl"),
    (10, "x"),
    (9, "ix"),
    (5, "v"),
    (4, "iv"),
    (1, "i"),
];

const HEBREW: Additive = &[
    (400, "ת"),
    (300, "ש"),
    (200, "ר"),
    (100, "ק"),
    (90, "צ"),
    (80, "פ"),
    (70, "ע"),
    (60, "ס"),
    (50, "נ"),
    (40, "מ"),
    (30, "ל"),
    (20, "כ"),
    (19, "יט"),
    (18, "יח"),
    (17, "יז"),
    (16, "טז"),
    (15, "טו"),
    (10, "י"),
    (9, "ט"),
    (8, "ח"),
    (7, "ז"),
    (6, "ו"),
    (5, "ה"),
    (4, "ד"),
    (3, "ג"),
    (2, "ב"),
    (1, "א"),
];

const GEORGIAN: &str = "აბგდევზჱთიკლმნჲოპჟრსტჳფქღყშჩცძწჭხჴჯჰ";
const GREEK: &str = "αβγδεζηθικλμνξοπρστυφχψω";
const HIRAGANA: &str = "あいうえおかきくけこさしすせそたちつてとなにぬねのはひふへほまみむめもやゆよらりるれろわゐゑをん";
const HIRAGANA_IROHA: &str = "いろはにほへとちりぬるをわかよたれそつねならむうゐのおくやまけふこえてあさきゆめみしゑひもせす";

/// The first digit of styles that have ten in a row, and what follows the counter of a list
fn digits(name: &str) -> Option<char> {
    Some(match name {
        "decimal" | "decimal-leading-zero" => '0',
        "arabic-indic" => '\u{660}',
        "bengali" => '\u{9e6}',
        "cambodian" | "khmer" => '\u{17e0}',
        "devanagari" => '\u{966}',
        "gujarati" => '\u{ae6}',
        "gurmukhi" => '\u{a66}',
        "kannada" => '\u{ce6}',
        "lao" => '\u{ed0}',
        "malayalam" => '\u{d66}',
        "mongolian" => '\u{1810}',
        "myanmar" => '\u{1040}',
        "oriya" => '\u{b66}',
        "persian" => '\u{6f0}',
        "tamil" => '\u{be6}',
        "telugu" => '\u{c66}',
        "thai" => '\u{e50}',
        "tibetan" => '\u{f20}',
        _ => return None,
    })
}

fn numeric(value: i64, zero: char, min_length: usize) -> String {
    let sign = if value < 0 { "-" } else { "" };
    let number = format!("{:0min_length$}", value.unsigned_abs());
    let digits = number.bytes().map(|digit| {
        let offset = u32::from(digit - b'0');
        char::from_u32(zero as u32 + offset).unwrap_or(char::from(digit))
    });
    sign.chars().chain(digits).collect()
}

/// Like a, b, …, z, aa, ab, …
fn alphabetic(value: i64, letters: impl Iterator<Item = char>) -> Option<String> {
    let letters: Vec<char> = letters.collect();
    let count = letters.len() as i64;
    if value < 1 || count < 2 {
        return None;
    }
    let mut result = Vec::new();
    let mut rest = value;
    while rest > 0 {
        rest -= 1;
        result.push(letters[(rest % count) as usize]);
        rest /= count;
    }
    Some(result.into_iter().rev().collect())
}

fn additive(value: i64, max: u32, parts: impl IntoIterator<Item = (u32, char)>) -> Option<String> {
    let mut rest = u32::try_from(value)
        .ok()
        .filter(|it| (1..=max).contains(it))?;
    let mut result = String::new();
    for (weight, part) in parts {
        while rest >= weight {
            result.push(part);
            rest -= weight;
        }
    }
    Some(result)
}

fn additive_str(value: i64, max: u32, parts: Additive) -> Option<String> {
    let mut rest = u32::try_from(value)
        .ok()
        .filter(|it| (1..=max).contains(it))?;
    let mut result = String::new();
    for (weight, part) in parts {
        while rest >= *weight {
            result.push_str(part);
            rest -= weight;
        }
    }
    Some(result)
}

/// 9000, 8000, …, 1000, 900, …, 1 with the letters in ascending order
fn descending(letters: impl DoubleEndedIterator<Item = char>) -> Vec<(u32, char)> {
    let mut parts: Vec<(u32, char)> = letters
        .enumerate()
        .map(|(index, letter)| {
            let index = index as u32;
            ((index % 9 + 1) * 10u32.pow(index / 9), letter)
        })
        .collect();
    parts.reverse();
    parts
}

fn named(name: &str, value: i64) -> Option<String> {
    let uppercase = |text: String| text.to_uppercase();
    if let Some(zero) = digits(name) {
        let min_length = if name == "decimal-leading-zero" { 2 } else { 1 };
        return Some(numeric(value, zero, min_length));
    }
    let katakana = |letters: &'static str| {
        letters
            .chars()
            .map(|letter| char::from_u32(letter as u32 + 0x60).unwrap_or(letter))
    };
    match name {
        "lower-alpha" | "lower-latin" => alphabetic(value, 'a'..='z'),
        "upper-alpha" | "upper-latin" => alphabetic(value, 'A'..='Z'),
        "lower-roman" => additive_str(value, 3999, ROMAN),
        "upper-roman" => additive_str(value, 3999, ROMAN).map(uppercase),
        "lower-greek" => alphabetic(value, GREEK.chars()),
        "hiragana" => alphabetic(value, HIRAGANA.chars()),
        "katakana" => alphabetic(value, katakana(HIRAGANA)),
        "hiragana-iroha" => alphabetic(value, HIRAGANA_IROHA.chars()),
        "katakana-iroha" => alphabetic(value, katakana(HIRAGANA_IROHA)),
        "armenian" | "upper-armenian" => additive(value, 9999, descending('Ա'..='Ք')),
        "lower-armenian" => additive(value, 9999, descending('ա'..='ք')),
        "georgian" => additive(value, 9999, descending(GEORGIAN.chars())),
        "hebrew" => additive_str(value, 999, HEBREW),
        "disc" => Some("•".into()),
        "circle" => Some("◦".into()),
        "square" => Some("▪".into()),
        "disclosure-open" => Some("▾".into()),
        "disclosure-closed" => Some("▸".into()),
        "cjk-decimal" => {
            const DIGITS: [char; 10] = ['〇', '一', '二', '三', '四', '五', '六', '七', '八', '九'];
            let number = value.to_string();
            let digits = number.chars().map(|digit| {
                let digit = digit.to_digit(10).map(|digit| DIGITS[digit as usize]);
                digit.unwrap_or('-')
            });
            Some(digits.collect())
        }
        _ => None,
    }
}

/// The `@counter-style` rules of a document
pub(crate) struct CounterStyles<'a> {
    pub(crate) stylist: Option<&'a Stylist>,
    pub(crate) guard: &'a SharedRwLockReadGuard<'a>,
}

/// How often a style can refer to another one
const MAX_REFERENCES: usize = 16;
/// Longer counters use the fallback style.
const MAX_LENGTH: usize = 120;

/// Where the text of a custom style comes from
enum Source<'a> {
    Named(Atom),
    Rule(&'a CounterStyleRule),
}

/// A style with everything that it extends
struct ResolvedStyle<'a> {
    source: Source<'a>,
    negative: Option<&'a Negative>,
    prefix: Option<&'a Symbol>,
    suffix: Option<&'a Symbol>,
    range: Option<&'a CounterRanges>,
    pad: Option<&'a Pad>,
    fallback: Option<&'a Atom>,
}

fn symbol_text(symbol: &Symbol) -> &str {
    match symbol {
        Symbol::String(text) => text,
        Symbol::Ident(ident) => &ident.0,
    }
}

impl<'a> CounterStyles<'a> {
    fn rule(&self, name: &Atom) -> Option<&'a CounterStyleRule> {
        let mut origins = self.stylist?.iter_extra_data_origins();
        let rule = origins.find_map(|(data, _)| data.counter_styles.get(name))?;
        Some(rule.read_with(self.guard))
    }

    fn resolve(&self, name: &Atom) -> Option<ResolvedStyle<'a>> {
        let mut rule = self.rule(name)?;
        let mut style = ResolvedStyle {
            source: Source::Rule(rule),
            negative: None,
            prefix: None,
            suffix: None,
            range: None,
            pad: None,
            fallback: None,
        };
        for _ in 0..MAX_REFERENCES {
            let descriptors = rule.descriptors();
            style.source = Source::Rule(rule);
            style.negative = style.negative.or(descriptors.negative.as_ref());
            style.prefix = style.prefix.or(descriptors.prefix.as_ref());
            style.suffix = style.suffix.or(descriptors.suffix.as_ref());
            style.range = style.range.or(descriptors.range.as_ref());
            style.pad = style.pad.or(descriptors.pad.as_ref());
            let fallback = descriptors.fallback.as_ref().map(|fallback| &fallback.0.0);
            style.fallback = style.fallback.or(fallback);
            let System::Extends(other) = rule.resolved_system() else {
                return Some(style);
            };
            match self.rule(&other.0) {
                Some(other) => rule = other,
                None => {
                    style.source = Source::Named(match named(&other.0, 1) {
                        Some(_) => other.0.clone(),
                        None => Atom::from("decimal"),
                    });
                    return Some(style);
                }
            }
        }
        // The styles extend each other.
        style.source = Source::Named(Atom::from("decimal"));
        Some(style)
    }

    /// The text of a counter with this value. Styles that don't exist or don't have the value use
    /// their fallback or decimal numbers instead.
    pub(crate) fn text(&self, style: &CounterStyle, value: i64) -> String {
        let text = match style {
            CounterStyle::None => return String::new(),
            CounterStyle::String(text) => return text.to_string(),
            CounterStyle::Name(name) => self.named_text(&name.0, value, 0),
            CounterStyle::Symbols { ty, symbols } => symbolic(*ty, &symbols.0, value),
        };
        text.unwrap_or_else(|| value.to_string())
    }

    fn named_text(&self, name: &Atom, value: i64, depth: usize) -> Option<String> {
        let Some(style) = self.resolve(name) else {
            return named(name, value);
        };
        style.text(value).or_else(|| {
            let fallback = style.fallback.filter(|_| depth < MAX_REFERENCES)?;
            self.named_text(fallback, value, depth + 1)
        })
    }

    /// The text of the marker in front of a list item
    pub(crate) fn marker(&self, style: &CounterStyle, value: i64) -> String {
        let text = self.text(style, value);
        match style {
            CounterStyle::None | CounterStyle::String(_) => text,
            CounterStyle::Symbols { .. } => format!("{text} "),
            CounterStyle::Name(name) => {
                let Some(style) = self.resolve(&name.0) else {
                    return format!("{text}{}", list_suffix(&name.0));
                };
                let prefix = style.prefix.map(symbol_text).unwrap_or_default();
                let suffix = match (style.suffix, &style.source) {
                    (Some(suffix), _) => symbol_text(suffix),
                    (None, Source::Named(name)) => list_suffix(name),
                    (None, Source::Rule(_)) => ". ",
                };
                format!("{prefix}{text}{suffix}")
            }
        }
    }

    pub(crate) fn has_rule(&self, name: &Atom) -> bool {
        self.rule(name).is_some()
    }
}

impl ResolvedStyle<'_> {
    fn is_in_range(&self, value: i64) -> bool {
        let ranges = self.range.map(|ranges| &ranges.0[..]).unwrap_or_default();
        if !ranges.is_empty() {
            let bound = |bound: &CounterBound, infinite: i64| match bound {
                CounterBound::Integer(integer) => integer.resolve().map_or(infinite, i64::from),
                CounterBound::Infinite => infinite,
            };
            return ranges.iter().any(|range| {
                (bound(&range.start, i64::MIN)..=bound(&range.end, i64::MAX)).contains(&value)
            });
        }
        let Source::Rule(rule) = &self.source else {
            return true;
        };
        match rule.resolved_system() {
            System::Alphabetic | System::Symbolic => value >= 1,
            System::Additive => value >= 0,
            _ => true,
        }
    }

    /// `None` if the style doesn't have the value
    fn text(&self, value: i64) -> Option<String> {
        if !self.is_in_range(value) {
            return None;
        }
        let has_sign = match &self.source {
            Source::Named(name) => digits(name).is_some(),
            Source::Rule(rule) => !matches!(
                rule.resolved_system(),
                System::Cyclic | System::Fixed { .. }
            ),
        };
        let is_negative = value < 0 && has_sign;
        let number = if is_negative {
            value.saturating_neg()
        } else {
            value
        };
        let mut text = match &self.source {
            Source::Named(name) => named(name, number)?,
            Source::Rule(rule) => rule_text(rule, number)?,
        };
        let (before, after) = match self.negative.filter(|_| is_negative) {
            Some(Negative(before, after)) => (
                symbol_text(before),
                after.as_ref().map(symbol_text).unwrap_or_default(),
            ),
            None if is_negative => ("-", ""),
            None => ("", ""),
        };
        if let Some(Pad(length, symbol)) = self.pad {
            let length = usize::try_from(length.resolve().unwrap_or(0)).unwrap_or(0);
            let count = |text: &str| text.chars().count();
            let used = count(before) + count(&text) + count(after);
            let missing = length.saturating_sub(used);
            if missing > MAX_LENGTH {
                return None;
            }
            text = symbol_text(symbol).repeat(missing) + &text;
        }
        Some(format!("{before}{text}{after}"))
    }
}

/// The text of a number that isn't negative, or of any number for some systems
fn rule_text(rule: &CounterStyleRule, value: i64) -> Option<String> {
    let descriptors = rule.descriptors();
    let symbols = descriptors.symbols.as_ref().map(|symbols| &symbols.0[..]);
    let symbols = symbols.unwrap_or_default();
    match rule.resolved_system() {
        System::Cyclic => symbolic(SymbolsType::Cyclic, symbols, value),
        System::Numeric => symbolic(SymbolsType::Numeric, symbols, value),
        System::Alphabetic => symbolic(SymbolsType::Alphabetic, symbols, value),
        System::Symbolic => symbolic(SymbolsType::Symbolic, symbols, value),
        System::Fixed { first_symbol_value } => {
            let first = first_symbol_value
                .as_ref()
                .and_then(|first| first.resolve());
            let index = value.checked_sub(i64::from(first.unwrap_or(1)))?;
            symbolic(SymbolsType::Fixed, symbols, index.checked_add(1)?)
        }
        System::Additive => {
            let parts = &descriptors.additive_symbols.as_ref()?.0;
            let mut text = String::new();
            let mut rest = value;
            for part in parts.iter() {
                let weight = i64::from(part.weight.resolve()?);
                let symbol = symbol_text(&part.symbol);
                if weight == 0 {
                    if value == 0 {
                        return Some(symbol.to_owned());
                    }
                    continue;
                }
                let times = usize::try_from(rest / weight).ok()?;
                if times > MAX_LENGTH {
                    return None;
                }
                text += &symbol.repeat(times);
                rest %= weight;
            }
            (rest == 0 && !text.is_empty()).then_some(text)
        }
        System::Extends(_) => None,
    }
}

fn symbolic(ty: SymbolsType, symbols: &[Symbol], value: i64) -> Option<String> {
    let count = symbols.len() as i64;
    if count == 0 {
        return None;
    }
    let symbol = |index: i64| symbol_text(&symbols[index.rem_euclid(count) as usize]);
    let positive = value >= 1;
    match ty {
        SymbolsType::Cyclic => Some(symbol(value - 1).to_owned()),
        SymbolsType::Fixed => (1..=count)
            .contains(&value)
            .then(|| symbol(value - 1).into()),
        // The symbol is repeated after the first round.
        SymbolsType::Symbolic => {
            let times = usize::try_from((value - 1) / count + 1).ok()?;
            (positive && times <= MAX_LENGTH).then(|| symbol(value - 1).repeat(times))
        }
        SymbolsType::Alphabetic | SymbolsType::Numeric => {
            let is_numeric = matches!(ty, SymbolsType::Numeric);
            if count < 2 || !positive && !is_numeric {
                return None;
            }
            let mut parts = Vec::new();
            let mut rest = value.abs();
            loop {
                if !is_numeric {
                    rest -= 1;
                }
                parts.push(symbol(rest % count));
                rest /= count;
                if rest == 0 {
                    break;
                }
            }
            if value < 0 {
                parts.push("-");
            }
            Some(parts.into_iter().rev().collect())
        }
    }
}

/// What follows the counter in front of a list item
fn list_suffix(name: &str) -> &'static str {
    match name {
        "cjk-decimal" | "hiragana" | "katakana" | "hiragana-iroha" | "katakana-iroha" => "、",
        "disc" | "circle" | "square" | "disclosure-open" | "disclosure-closed" => " ",
        _ => ". ",
    }
}

#[cfg(test)]
mod tests {
    use super::named;

    #[test]
    fn counters_are_written_in_their_style() {
        for (name, value, expected) in [
            ("lower-roman", 1994, "mcmxciv"),
            ("upper-roman", 4, "IV"),
            ("lower-alpha", 26, "z"),
            ("upper-latin", 27, "AA"),
            ("lower-greek", 3, "γ"),
            ("armenian", 1996, "ՌՋՂԶ"),
            ("georgian", 21, "კა"),
            ("hebrew", 16, "טז"),
            ("decimal-leading-zero", -5, "-05"),
            ("thai", 10, "๑๐"),
            ("katakana", 2, "イ"),
        ] {
            assert_eq!(named(name, value).as_deref(), Some(expected), "{name}");
        }
        for (name, value) in [("lower-roman", 0), ("lower-alpha", 0), ("hebrew", 1000)] {
            assert_eq!(named(name, value), None, "{name}");
        }
    }
}
