//! Character encodings of documents. Most pages are UTF-8, but many old ones aren't. See
//! <https://html.spec.whatwg.org/multipage/parsing.html#determining-the-character-encoding>.

use std::borrow::Cow;

use chardetng::Utf8Detection;
use encoding_rs::{EncoderResult, ISO_2022_JP, UTF_16BE, UTF_16LE, WINDOWS_1252, X_USER_DEFINED};
pub use encoding_rs::{Encoding, UTF_8};
use url::Url;

/// How much of a page is searched for a declaration outside of its head
const PRESCAN_LENGTH: usize = 1024;

/// The encoding in the `Content-Type` of a response
pub fn encoding_of_content_type(content_type: &str) -> Option<&'static Encoding> {
    content_type.split(';').skip(1).find_map(|parameter| {
        let (name, value) = parameter.split_once('=')?;
        let is_charset = name.trim().eq_ignore_ascii_case("charset");
        let label = value.trim().trim_matches(['"', '\'']);
        is_charset.then(|| Encoding::for_label(label.as_bytes()))?
    })
}

/// Turns the bytes of a page into text. `container` is the encoding of the document around a
/// frame, if that has the same origin.
pub fn decode_html<'a>(
    bytes: &'a [u8],
    content_type: Option<&str>,
    container: Option<&'static Encoding>,
) -> (Cow<'a, str>, &'static Encoding) {
    let encoding = Encoding::for_bom(bytes)
        .map(|(encoding, _)| encoding)
        .or_else(|| encoding_of_content_type(content_type?))
        .or_else(|| declared_encoding(bytes))
        .or_else(|| {
            // XML is UTF-8 unless it says something else.
            let essence = content_type?.split(';').next()?.trim().to_ascii_lowercase();
            (essence.ends_with("/xml") || essence.ends_with("+xml")).then_some(UTF_8)
        })
        .or_else(|| container.filter(|encoding| encoding.is_ascii_compatible()))
        .unwrap_or_else(|| {
            // Servers have to say that pages are UTF-8, but files have nobody who could.
            let utf8 = match content_type {
                Some(_) => Utf8Detection::Deny,
                None => Utf8Detection::Allow,
            };
            guess_encoding(bytes, utf8)
        });
    let (text, encoding, _) = encoding.decode(bytes);
    (text, encoding)
}

/// The markup to show for the response at a URL. Images and plain text get a page around them.
pub fn page_of_response<'a>(
    url: &str,
    bytes: &'a [u8],
    content_type: Option<&str>,
    container: Option<&'static Encoding>,
) -> (Cow<'a, str>, &'static Encoding) {
    let essence = content_type.and_then(|it| it.split(';').next());
    let essence = essence.map(|it| it.trim().to_ascii_lowercase());
    let is_image = match &essence {
        Some(essence) => essence.starts_with("image/"),
        None => image::guess_format(bytes).is_ok(),
    };
    if is_image {
        let url = html_escape::encode_double_quoted_attribute(url);
        let style = "body { margin: 0 } img { display: block }";
        let page = format!("<!DOCTYPE html><style>{style}</style><img src=\"{url}\">");
        return (page.into(), UTF_8);
    }
    let is_plain = essence.is_some_and(|essence| {
        matches!(
            essence.as_str(),
            "text/plain" | "text/css" | "text/javascript" | "application/javascript"
        ) || essence == "application/json"
            || essence.ends_with("+json")
    });
    if is_plain {
        let bom = Encoding::for_bom(bytes).map(|(encoding, _)| encoding);
        let encoding = bom
            .or_else(|| encoding_of_content_type(content_type?))
            .unwrap_or_else(|| guess_encoding(bytes, Utf8Detection::Allow));
        let (text, encoding, _) = encoding.decode(bytes);
        let text = html_escape::encode_text(&text);
        let style = "pre { word-wrap: break-word; white-space: pre-wrap }";
        // The parser drops one line break at the start.
        let page = format!("<!DOCTYPE html><style>{style}</style><pre>\n{text}</pre>");
        return (page.into(), encoding);
    }
    decode_html(bytes, content_type, container)
}

/// Turns the bytes of a script or stylesheet into text. `fallback` is for those that don't say.
pub fn decode_text<'a>(
    bytes: &'a [u8],
    content_type: Option<&str>,
    fallback: &'static Encoding,
) -> Cow<'a, str> {
    let encoding = content_type.and_then(encoding_of_content_type);
    encoding.unwrap_or(fallback).decode(bytes).0
}

/// For pages that don't say
fn guess_encoding(bytes: &[u8], utf8: Utf8Detection) -> &'static Encoding {
    if bytes.is_ascii() {
        return WINDOWS_1252;
    }
    let mut detector = chardetng::EncodingDetector::new(chardetng::Iso2022JpDetection::Allow);
    detector.feed(bytes, true);
    detector.guess(None, utf8)
}

/// The encoding that a page declares in a `<meta>` or an XML declaration. Browsers look for the
/// former in the first 1024 bytes and start again if they come upon one later in the `<head>`.
pub fn declared_encoding(bytes: &[u8]) -> Option<&'static Encoding> {
    if bytes.starts_with(b"<?xml") {
        let end = bytes.iter().position(|byte| *byte == b'>')?;
        let declaration = String::from_utf8_lossy(&bytes[..end]);
        if let Some((_, rest)) = declaration.split_once("encoding") {
            let value = rest.trim_start().strip_prefix('=')?.trim_start();
            let quote = value.chars().next().filter(|c| matches!(c, '"' | '\''))?;
            let label = value[1..].split(quote).next()?;
            return for_declaration(label);
        }
    }

    let mut has_left_head = false;
    let mut position = 0;
    while position < bytes.len() {
        if has_left_head && position >= PRESCAN_LENGTH {
            return None;
        }
        let rest = &bytes[position..];
        if rest.starts_with(b"<!--") {
            // The two dashes at the start can be those at the end.
            let end = rest[2..].windows(3).position(|it| it == b"-->")?;
            position += 2 + end + 3;
            continue;
        }
        let is_space = |byte: u8| byte.is_ascii_whitespace() || byte == b'/';
        if rest.len() > 5 && rest[..5].eq_ignore_ascii_case(b"<meta") && is_space(rest[5]) {
            let mut attributes = Attributes(&rest[5..]);
            if let Some(encoding) = encoding_of_meta(&mut attributes) {
                return Some(encoding);
            }
            position = bytes.len() - attributes.0.len();
        } else if rest[0] == b'<'
            && rest[1..]
                .iter()
                .find(|byte| **byte != b'/')
                .is_some_and(|byte| byte.is_ascii_alphabetic())
            && (rest.get(1) != Some(&b'/') || rest.get(2) != Some(&b'/'))
        {
            let end = rest
                .iter()
                .position(|it| it.is_ascii_whitespace() || *it == b'>');
            let end = end?;
            let in_head = [
                "html",
                "head",
                "title",
                "script",
                "style",
                "link",
                "base",
                "noscript",
                "/title",
                "/script",
                "/style",
                "/noscript",
            ];
            let mut in_head = in_head.iter();
            has_left_head |= !in_head.any(|it| rest[1..end].eq_ignore_ascii_case(it.as_bytes()));
            let mut attributes = Attributes(&rest[end..]);
            attributes.by_ref().for_each(drop);
            position = bytes.len() - attributes.0.len();
            // There is only text in these.
            let raw = [&b"script"[..], b"style", b"title", b"textarea"];
            if let Some(name) = raw.iter().find(|it| rest[1..end].eq_ignore_ascii_case(it)) {
                let text = &bytes[position..];
                let is_end =
                    |it: &[u8]| it.starts_with(b"</") && it[2..].eq_ignore_ascii_case(name);
                position += text.windows(name.len() + 2).position(is_end)?;
                continue;
            }
        } else if rest.len() > 1 && rest[0] == b'<' && matches!(rest[1], b'!' | b'/' | b'?') {
            position += rest.iter().position(|byte| *byte == b'>')?;
        }
        position += 1;
    }
    None
}

fn encoding_of_meta(attributes: &mut Attributes<'_>) -> Option<&'static Encoding> {
    let mut names = Vec::new();
    let mut is_pragma = false;
    let mut needs_pragma = None;
    let mut charset: Option<Option<&'static Encoding>> = None;
    for (name, value) in attributes.by_ref() {
        if names.contains(&name) {
            continue;
        }
        match name.as_slice() {
            b"http-equiv" => is_pragma = value == b"content-type",
            b"content" => {
                if charset.is_none()
                    && let Some(encoding) = encoding_of_meta_content(&value)
                {
                    charset = Some(Some(encoding));
                    needs_pragma = Some(true);
                }
            }
            b"charset" => {
                charset = Some(Encoding::for_label(&value));
                needs_pragma = Some(false);
            }
            _ => {}
        }
        names.push(name);
    }
    if needs_pragma? && !is_pragma {
        return None;
    }
    Some(adjusted(charset??))
}

/// See <https://html.spec.whatwg.org/multipage/urls-and-fetching.html#extracting-character-encodings-from-meta-elements>.
fn encoding_of_meta_content(content: &[u8]) -> Option<&'static Encoding> {
    let content = String::from_utf8_lossy(content);
    let mut rest = &*content;
    let value = loop {
        rest = rest.split_once("charset")?.1;
        if let Some(value) = rest.trim_start().strip_prefix('=') {
            break value.trim_start();
        }
    };
    let label = match value.chars().next()? {
        quote @ ('"' | '\'') => value[1..].split_once(quote)?.0,
        _ => {
            let is_end = |c: char| c.is_ascii_whitespace() || c == ';';
            value.split(is_end).next()?
        }
    };
    Encoding::for_label(label.as_bytes())
}

fn for_declaration(label: &str) -> Option<&'static Encoding> {
    Encoding::for_label(label.as_bytes()).map(adjusted)
}

/// A declaration that could be read can't be in UTF-16.
fn adjusted(encoding: &'static Encoding) -> &'static Encoding {
    match encoding {
        it if it == UTF_16BE || it == UTF_16LE => UTF_8,
        it if it == X_USER_DEFINED => WINDOWS_1252,
        it => it,
    }
}

/// The attributes at the start of the bytes, with names and values in lower case
struct Attributes<'a>(&'a [u8]);

impl Iterator for Attributes<'_> {
    type Item = (Vec<u8>, Vec<u8>);

    fn next(&mut self) -> Option<Self::Item> {
        let skip = |bytes: &mut &[u8], is_skipped: &dyn Fn(u8) -> bool| {
            let end = bytes.iter().position(|byte| !is_skipped(*byte));
            *bytes = &bytes[end.unwrap_or(bytes.len())..];
        };
        let is_space = |byte: u8| byte.is_ascii_whitespace();
        let rest = &mut self.0;
        skip(rest, &|byte| is_space(byte) || byte == b'/');
        if matches!(rest.first(), None | Some(b'>')) {
            return None;
        }
        let mut name = Vec::new();
        let mut value = Vec::new();
        while let Some(&byte) = rest.first() {
            if is_space(byte) || matches!(byte, b'/' | b'>') || byte == b'=' && !name.is_empty() {
                break;
            }
            name.push(byte.to_ascii_lowercase());
            *rest = &rest[1..];
        }
        skip(rest, &is_space);
        if rest.first() != Some(&b'=') {
            return Some((name, value));
        }
        *rest = &rest[1..];
        skip(rest, &is_space);
        let quote = rest
            .first()
            .copied()
            .filter(|it| matches!(it, b'"' | b'\''));
        if quote.is_some() {
            *rest = &rest[1..];
        }
        while let Some(&byte) = rest.first() {
            let is_end = match quote {
                Some(quote) => byte == quote,
                None => is_space(byte) || byte == b'>',
            };
            if is_end {
                break;
            }
            value.push(byte.to_ascii_lowercase());
            *rest = &rest[1..];
        }
        if quote.is_some() {
            *rest = rest.get(1..).unwrap_or_default();
        }
        Some((name, value))
    }
}

/// Encodes text and escapes all bytes but those that are `kept`. Characters that the encoding
/// doesn't have become character references.
/// <https://url.spec.whatwg.org/#string-percent-encode-after-encoding>
fn percent_encode(text: &str, encoding: &'static Encoding, kept: impl Fn(u8) -> bool) -> String {
    let mut result = String::with_capacity(text.len());
    let mut encoder = encoding.output_encoding().new_encoder();
    let mut rest = text;
    let mut buffer = [0; 1024];
    loop {
        let (state, read, written) =
            encoder.encode_from_utf8_without_replacement(rest, &mut buffer, true);
        rest = &rest[read..];
        for &byte in &buffer[..written] {
            match kept(byte) {
                true => result.push(char::from(byte)),
                false => result.push_str(percent_encoding::percent_encode_byte(byte)),
            }
        }
        match state {
            EncoderResult::InputEmpty => return result,
            EncoderResult::OutputFull => {}
            EncoderResult::Unmappable(c) => {
                result.push_str(&format!("%26%23{}%3B", u32::from(c)));
            }
        }
    }
}

/// A name or value of a form in `application/x-www-form-urlencoded`
pub(crate) fn encode_form_text(text: &str, encoding: &'static Encoding) -> String {
    let is_kept =
        |byte: u8| byte.is_ascii_alphanumeric() || matches!(byte, b'*' | b'-' | b'.' | b'_' | b' ');
    percent_encode(text, encoding, is_kept).replace(' ', "+")
}

/// Resolves a URL that is written in a document with this encoding, which the query is sent in.
pub fn resolve_url(base: Option<&Url>, raw: &str, encoding: &'static Encoding) -> Option<Url> {
    let mut url = match base {
        Some(base) => base.join(raw).ok()?,
        None => Url::parse(raw).ok()?,
    };
    let is_legacy = encoding.output_encoding() != UTF_8;
    // Control characters aren't the same in this one.
    let is_unchanged = raw.is_ascii() && encoding != ISO_2022_JP;
    if !is_legacy || is_unchanged || !matches!(url.scheme(), "http" | "https" | "ftp" | "file") {
        return Some(url);
    }
    let without_fragment = raw.split('#').next().unwrap_or_default();
    let Some((_, query)) = without_fragment.split_once('?') else {
        return Some(url);
    };
    let query = query.trim_end_matches(|c: char| c <= ' ');
    let query: String = query
        .chars()
        .filter(|c| !matches!(c, '\t' | '\n' | '\r'))
        .collect();
    let is_kept = |byte: u8| {
        (0x21..=0x7e).contains(&byte) && !matches!(byte, b'"' | b'#' | b'<' | b'>' | b'\'')
    };
    url.set_query(Some(&percent_encode(&query, encoding, is_kept)));
    Some(url)
}

#[cfg(test)]
mod tests {
    use super::*;
    use encoding_rs::{BIG5, ISO_2022_JP, ISO_8859_5, SHIFT_JIS, WINDOWS_1251};

    #[test]
    fn declarations_are_found() {
        for (html, expected) in [
            ("<!doctype html><meta charset=big5>", Some(BIG5)),
            ("<META  CHARSET = 'Shift_JIS' >", Some(SHIFT_JIS)),
            (
                "<!-- <meta charset=big5> --><meta charset=\"sjis\">",
                Some(SHIFT_JIS),
            ),
            ("<p title='<meta charset=big5>'>", None),
            ("</p title='<meta charset=big5>'><meta charset=sjis/>", None),
            ("<meta charset=utf-16>", Some(UTF_8)),
            ("<meta charset=unknown><meta charset=big5>", Some(BIG5)),
            (
                "<meta http-equiv=Content-Type content='text/html; charset=iso-8859-5'>",
                Some(ISO_8859_5),
            ),
            ("<meta content='text/html; charset=iso-8859-5'>", None),
            ("<?xml version='1.0' encoding='big5'?><html>", Some(BIG5)),
            ("<title>charset=big5</title>", None),
            ("<script>'<meta charset=big5>'</script>", None),
            (
                "<title>a</title><style></style ><meta charset=big5>",
                Some(BIG5),
            ),
        ] {
            assert_eq!(declared_encoding(html.as_bytes()), expected, "{html}");
        }
        let far_away = format!("{}<meta charset=big5>", " ".repeat(1024));
        assert_eq!(declared_encoding(far_away.as_bytes()), Some(BIG5));
        let xhtml = decode_html("é".as_bytes(), Some("application/xhtml+xml"), None);
        assert_eq!(xhtml.0, "é");
        let in_body = format!("<p>{far_away}");
        assert_eq!(declared_encoding(in_body.as_bytes()), None);
    }

    #[test]
    fn pages_are_decoded() {
        let (bytes, ..) = SHIFT_JIS.encode("<meta charset=shift_jis>日本語");
        let (text, encoding) = decode_html(&bytes, None, None);
        assert_eq!(
            (&*text, encoding),
            ("<meta charset=shift_jis>日本語", SHIFT_JIS)
        );
        // The header counts more, and a byte order mark most.
        let header = Some("text/html; charset=\"windows-1252\"");
        assert_eq!(decode_html(&bytes, header, None).1, WINDOWS_1252);
        assert_eq!(decode_html("\u{feff}é".as_bytes(), header, None).0, "é");
        // Without any of that
        let (bytes, ..) = WINDOWS_1251.encode("Привет, это старая страница на русском языке");
        assert_eq!(decode_html(&bytes, None, None).1, WINDOWS_1251);
        assert_eq!(decode_html("Schöne Grüße".as_bytes(), None, None).1, UTF_8);
        assert_eq!(decode_html(b"Hello", None, None).1, WINDOWS_1252);
        assert_eq!(decode_html(b"Hello", None, Some(BIG5)).1, BIG5);
    }

    #[test]
    fn queries_are_in_the_encoding_of_the_document() {
        let resolve = |raw, encoding| {
            let base = Url::parse("https://example.com/a").unwrap();
            resolve_url(Some(&base), raw, encoding).unwrap().to_string()
        };
        assert_eq!(
            resolve("?é#é", WINDOWS_1252),
            "https://example.com/a?%E9#%C3%A9"
        );
        assert_eq!(resolve("/é?é", UTF_8), "https://example.com/%C3%A9?%C3%A9");
        assert_eq!(
            resolve("?日", WINDOWS_1252),
            "https://example.com/a?%26%2326085%3B"
        );
        assert_eq!(
            resolve("?a日", ISO_2022_JP),
            "https://example.com/a?a%1B$BF|%1B(B"
        );
        assert_eq!(resolve("mailto:a?é", WINDOWS_1252), "mailto:a?%C3%A9");
        assert_eq!(encode_form_text("é ~", WINDOWS_1252), "%E9+%7E");
    }
}
