//! Content security policies, which keep injected scripts from running.

use std::sync::Arc;

use blitz_dom::csp::DocumentPolicies;
use blitz_dom::{Document as _, DocumentConfig};
use blitz_vibey_script::ScriptDocument;

/// Run a page with a policy, whose first script has the nonce `n`.
fn run(policy: &str, html: &str) -> Vec<String> {
    let url = "https://page.test/";
    let headers = [(policy.to_owned(), false)];
    let config = DocumentConfig {
        base_url: Some(url.to_owned()),
        policies: Arc::new(DocumentPolicies::new(&headers, &url.parse().unwrap())),
        ..DocumentConfig::default()
    };
    let html = format!(
        "<script nonce=n>
        const log = (...values) => __blitz_send_message(values.map(String).join(' '));
        document.addEventListener('securitypolicyviolation', (event) => {{
            log('blocked', event.effectiveDirective, event.blockedURI, event.target.id ?? '');
        }});
        </script>{html}"
    );
    let mut doc = ScriptDocument::from_html(&html, config);
    doc.execute_scripts();
    for _ in 0..5 {
        doc.poll(None);
        doc.inner_mut().resolve_at_frame_time();
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    doc.take_messages()
}

#[test]
fn injected_code_does_not_run() {
    let messages = run(
        "script-src 'nonce-n'",
        "<img id=image src=x onerror=\"log('attribute')\" onclick=\"log('attribute')\">
        <script id=inline>log('inline')</script>
        <a id=link href=\"javascript:log('link')\">x</a>
        <script nonce=n>
        image.click();
        link.click();
        const script = document.createElement('script');
        script.textContent = 'log(\"inserted\")';
        document.body.append(script);
        try { eval('log(\"eval\")'); } catch (error) { log(error.name); }
        try { new Function('log(\"function\")')(); } catch (error) { log(error.name); }
        setTimeout('log(\"timer\")');
        setTimeout(() => log('fine'));
        </script>",
    );
    let (blocked, others): (Vec<_>, Vec<_>) = messages
        .iter()
        .partition(|message| message.starts_with("blocked"));
    assert_eq!(others, ["EvalError", "EvalError", "fine"]);
    let count = |text: &str| blocked.iter().filter(|it| it.contains(text)).count();
    assert_eq!(count("script-src-elem inline"), 3, "{blocked:?}");
    assert!(blocked.contains(&&"blocked script-src-elem inline inline".to_owned()));
    assert!(blocked.contains(&&"blocked script-src-attr inline image".to_owned()));
    assert_eq!(count("script-src eval"), 3, "{blocked:?}");
}

#[test]
fn pages_without_these_restrictions_run_everything() {
    let messages = run(
        "img-src 'none'",
        "<p id=p onclick=\"log('attribute')\"></p><script>
        p.click();
        eval('log(\"eval\")');
        setTimeout('log(\"timer\"); var made_by_timer = 1', 0);
        setTimeout(() => log(made_by_timer), 1);
        </script>",
    );
    assert_eq!(messages, ["attribute", "eval", "timer", "1"]);
}

#[test]
fn styles_need_permission_unless_scripts_set_them() {
    let messages = run(
        "style-src 'nonce-n'",
        "<style>#p { color: red }</style><style nonce=n>#p { width: 7px }</style>
        <p id=p style='height: 5px'></p>
        <script>
        const style = getComputedStyle(p);
        log(style.color, style.width, style.height === '5px');
        p.setAttribute('style', 'height: 6px');
        log(style.height === '6px');
        p.style.height = '8px';
        log(style.height);
        </script>",
    );
    assert_eq!(messages[..3], ["rgb(0, 0, 0) 7px false", "false", "8px"]);
    assert_eq!(messages.len(), 6, "{messages:?}");
}

#[test]
fn policies_can_be_in_the_page() {
    let html = "<head><meta http-equiv=Content-Security-Policy content=\"script-src 'nonce-n'; connect-src 'none'\">
        <script>__blitz_send_message('blocked')</script>
        <script nonce=n>
        fetch('https://page.test/').catch((error) => __blitz_send_message(error.name));
        </script></head>";
    let config = DocumentConfig {
        base_url: Some("https://page.test/".to_owned()),
        ..DocumentConfig::default()
    };
    let mut doc = ScriptDocument::from_html(html, config);
    doc.execute_scripts();
    doc.poll(None);
    assert_eq!(doc.take_messages(), ["TypeError"]);
}

#[test]
fn policies_in_the_page_are_for_what_follows() {
    let html = "<head><script>const log = __blitz_send_message; log('before');</script>
        <style>p { width: 7px }</style>
        <meta http-equiv=Content-Security-Policy content=\"default-src 'none'; script-src 'nonce-n'\">
        <script>log('after')</script><style>p { width: 8px }</style></head>
        <body><p id=p></p><script nonce=n>log(getComputedStyle(p).width)</script>";
    let mut doc = ScriptDocument::from_html(html, DocumentConfig::default());
    doc.execute_scripts();
    assert_eq!(doc.take_messages(), ["before", "7px"]);
}

#[test]
fn scripts_and_styles_match_their_integrity() {
    // That of `log('ok')`
    let html = "<script>const log = __blitz_send_message;</script>
        <script src=\"data:,log('ok')\" integrity=\"sha256-SCRIPT\"></script>
        <script src=\"data:,log('bad')\" integrity=\"sha256-SCRIPT\" onerror=\"log('error')\"></script>";
    let digest = "grn7TP2Mm7VDUoCy84afGWOQaap/iwDPTJjbVkCF9lA=";
    let html = html.replace("SCRIPT", digest);
    let mut doc = ScriptDocument::from_html(&html, DocumentConfig::default());
    doc.execute_scripts();
    assert_eq!(doc.take_messages(), ["ok", "error"]);
}

#[test]
fn trust_passes_on_to_scripts_of_scripts() {
    let messages = run(
        "script-src 'nonce-n' 'strict-dynamic'",
        "<script nonce=n>
        const script = document.createElement('script');
        script.textContent = 'log(\"inserted\")';
        document.body.append(script);
        document.write('<script>log(\"written\")<\\/script>');
        </script>
        <script x=\"<script\" nonce=n>log('injected')</script>
        <script src=\"data:,log('parsed')\"></script>",
    );
    let others: Vec<_> = messages
        .iter()
        .filter(|it| !it.starts_with("blocked"))
        .collect();
    assert_eq!(others, ["inserted"]);
    assert_eq!(messages.len(), 4, "{messages:?}");
}
