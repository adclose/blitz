//! Text of counters, in the predefined styles of <https://drafts.csswg.org/css-counter-styles-3/>

use style::counter_style::{CounterStyle, Symbol, SymbolsType};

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

/// The text of a counter with this value. Styles that don't exist or don't have the value use
/// decimal numbers instead.
pub(crate) fn counter_text(style: &CounterStyle, value: i64) -> String {
    let text = match style {
        CounterStyle::None => return String::new(),
        CounterStyle::String(text) => return text.to_string(),
        CounterStyle::Name(name) => named(&name.0, value),
        CounterStyle::Symbols { ty, symbols } => {
            let symbols: Vec<String> = symbols
                .0
                .iter()
                .map(|symbol| match symbol {
                    Symbol::String(text) => text.to_string(),
                    Symbol::Ident(ident) => ident.0.to_string(),
                })
                .collect();
            symbolic(*ty, &symbols, value)
        }
    };
    text.unwrap_or_else(|| value.to_string())
}

fn symbolic(ty: SymbolsType, symbols: &[String], value: i64) -> Option<String> {
    let count = symbols.len() as i64;
    if count == 0 {
        return None;
    }
    let symbol = |index: i64| symbols[index.rem_euclid(count) as usize].as_str();
    let positive = value >= 1;
    match ty {
        SymbolsType::Cyclic => Some(symbol(value - 1).to_owned()),
        SymbolsType::Fixed => (1..=count)
            .contains(&value)
            .then(|| symbol(value - 1).into()),
        // The symbol is repeated after the first round.
        SymbolsType::Symbolic => {
            let times = ((value - 1) / count + 1).min(1000) as usize;
            positive.then(|| symbol(value - 1).repeat(times))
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
pub(crate) fn list_suffix(name: &str) -> &'static str {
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
