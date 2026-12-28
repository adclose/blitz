//! Numbers, dates and names in other languages

use blitz_dom::{Document, DocumentConfig};
use blitz_vibey_script::ScriptDocument;

/// What each of the expressions gives
fn evaluate(expressions: &[(&str, &str)]) {
    let list = expressions
        .iter()
        .map(|(expression, _)| format!("() => {expression},"))
        .collect::<String>();
    let html = format!(
        "<body><script>
        for (const evaluate of [{list}]) __blitz_send_message(String(evaluate()).replaceAll('\\u202f', ' ').replaceAll('\\u00a0', ' '));
        </script>"
    );
    let doc = ScriptDocument::from_html(&html, DocumentConfig::default());
    let mut doc = doc.with_virtual_time().without_timer_thread();
    doc.execute_scripts();
    doc.poll(None);
    assert_eq!(doc.take_js_errors(), Vec::<String>::new());
    let results = doc.take_messages();
    let expected: Vec<_> = expressions
        .iter()
        .map(|(expression, result)| format!("{expression} is {result}"))
        .collect();
    let results: Vec<_> = expressions
        .iter()
        .zip(results)
        .map(|((expression, _), result)| format!("{expression} is {result}"))
        .collect();
    assert_eq!(results, expected);
}

#[test]
fn numbers() {
    evaluate(&[
        ("(1234567.891).toLocaleString()", "1,234,567.891"),
        ("(1234.5).toLocaleString('de-DE')", "1.234,5"),
        (
            "(1234.5).toLocaleString('en-US', { style: 'currency', currency: 'USD' })",
            "$1,234.50",
        ),
        (
            "(5).toLocaleString('en-US', { style: 'currency', currency: 'USD', minimumFractionDigits: 0 })",
            "$5",
        ),
        (
            "(1234.5).toLocaleString('de-DE', { style: 'currency', currency: 'EUR' })",
            "1.234,50 €",
        ),
        (
            "(1234.5).toLocaleString('ja-JP', { style: 'currency', currency: 'JPY' })",
            "¥1,235",
        ),
        (
            "(-3).toLocaleString('en', { style: 'currency', currency: 'USD', currencySign: 'accounting' })",
            "($3.00)",
        ),
        ("(0.256).toLocaleString('en', { style: 'percent' })", "26%"),
        (
            "Intl.NumberFormat('en', { notation: 'compact' }).format(1234567)",
            "1.2M",
        ),
        (
            "new Intl.NumberFormat('en', { style: 'unit', unit: 'mile-per-hour' }).format(60)",
            "60 mph",
        ),
        (
            "new Intl.NumberFormat('en', { style: 'currency', currency: 'USD' }).formatToParts(1234.5).map((it) => it.type)",
            "currency,integer,group,integer,decimal,fraction",
        ),
        (
            "(() => { try { new Intl.NumberFormat('en', { style: 'currency' }); } catch (error) { return error.name; } })()",
            "TypeError",
        ),
        ("12n.toLocaleString('en', { style: 'percent' })", "1,200%"),
    ]);
}

#[test]
fn dates() {
    evaluate(&[
        (
            "new Date(0).toLocaleDateString('en-US', { timeZone: 'UTC' })",
            "1/1/1970",
        ),
        (
            "new Date(0).toLocaleDateString('en-US', { timeZone: 'UTC', year: 'numeric', month: 'long', day: 'numeric' })",
            "January 1, 1970",
        ),
        (
            "new Date(0).toLocaleDateString('fr-FR', { timeZone: 'UTC', weekday: 'long', day: 'numeric', month: 'long' })",
            "jeudi 1 janvier",
        ),
        (
            "new Date(0).toLocaleTimeString('en-US', { timeZone: 'America/New_York', hour: 'numeric', minute: '2-digit' })",
            "7:00 PM",
        ),
        (
            "new Date(0).toLocaleTimeString('en-US', { timeZone: 'America/New_York', hour: 'numeric', timeZoneName: 'short' })",
            "7 PM EST",
        ),
        (
            "typeof Intl.DateTimeFormat().resolvedOptions().timeZone",
            "string",
        ),
        (
            "new Intl.DateTimeFormat('de', { hour: 'numeric' }).resolvedOptions().hourCycle",
            "h23",
        ),
    ]);
}

#[test]
fn names_and_relative_times() {
    evaluate(&[
        (
            "new Intl.RelativeTimeFormat('en').format(-3, 'hours')",
            "3 hours ago",
        ),
        (
            "new Intl.RelativeTimeFormat('en', { numeric: 'auto' }).format(1, 'day')",
            "tomorrow",
        ),
        (
            "new Intl.RelativeTimeFormat('es').format(2, 'week')",
            "dentro de 2 semanas",
        ),
        (
            "new Intl.DisplayNames('en', { type: 'region' }).of('JP')",
            "Japan",
        ),
        (
            "new Intl.DisplayNames('en', { type: 'language' }).of('pt-BR')",
            "Brazilian Portuguese",
        ),
        (
            "new Intl.PluralRules('en', { type: 'ordinal' }).select(2)",
            "two",
        ),
        (
            "new Intl.ListFormat('en').format(['a', 'b', 'c'])",
            "a, b, and c",
        ),
        (
            "['z', 'ä', 'a'].sort(new Intl.Collator('de').compare)",
            "a,ä,z",
        ),
        (
            "Intl.supportedValuesOf('timeZone').includes('America/Denver')",
            "true",
        ),
        (
            "[...new Intl.Segmenter('en', { granularity: 'word' }).segment('Hi there')].length",
            "3",
        ),
    ]);
}
