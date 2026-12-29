//! What `navigator`, dialogs and images need from outside of the script engine: see
//! `bootstrap/navigator.js` and `bootstrap/document.js`.

use std::sync::Arc;
use std::time::Duration;

use blitz_traits::events::BlitzPointerId;
use blitz_traits::shell::{PageDialog, PageDialogKind};
use boa_engine::object::builtins::JsArray;
use boa_engine::{Context, JsArgs, JsResult, JsValue};

use super::{NativeFnPtr, dom_ctx, dom_exception, js_str, this_node_id, to_rust_string};

pub(crate) const FUNCTIONS: &[NativeFnPtr] = &[
    environment,
    set_clipboard,
    is_active,
    has_been_active,
    dialog,
    capture,
    image_state,
    super::document::create_doctype,
    super::document::create_processing_instruction,
];

/// How long after a click or key press the page may do what users have to ask for
const ACTIVATION: Duration = Duration::from_secs(5);

fn environment(_: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let platform = if cfg!(target_os = "windows") {
        "Win32"
    } else if cfg!(target_os = "macos") {
        "MacIntel"
    } else {
        "Linux x86_64"
    };
    // More would only help to recognize users.
    let threads = std::thread::available_parallelism().map_or(2, |count| count.get().clamp(2, 8));
    let is_secure = match &ctx.frame.origin {
        url::Origin::Tuple(scheme, host, _) => {
            let host = host.to_string();
            let is_local = host == "localhost"
                || host.ends_with(".localhost")
                || host == "[::1]"
                || host
                    .parse::<std::net::Ipv4Addr>()
                    .is_ok_and(|address| address.is_loopback());
            matches!(scheme.as_str(), "https" | "wss") || is_local
        }
        url::Origin::Opaque(_) => false,
    };
    let values: [JsValue; 4] = [
        js_str("Mozilla/5.0 (compatible; Blitz)"),
        js_str(platform),
        JsValue::from(threads as u32),
        is_secure.into(),
    ];
    Ok(JsArray::from_iter(values, context).into())
}

fn is_active(_: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let last = ctx.state.borrow().last_activation;
    Ok(last.is_some_and(|last| last.elapsed() < ACTIVATION).into())
}

fn has_been_active(_: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let has_been = ctx.state.borrow().last_activation.is_some();
    Ok(has_been.into())
}

fn set_clipboard(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let text = to_rust_string(args.get_or_undefined(0), context)?;
    let shell = Arc::clone(&ctx.doc.borrow().shell_provider);
    Ok(shell.set_clipboard_text(text).is_ok().into())
}

/// `alert()`, `confirm()` and `prompt()`
fn dialog(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    /// How many dialogs a page can show before the user does something in it
    const MAX_DIALOGS: u32 = 5;
    /// Longer messages may not fit on the screen, with the buttons below them.
    const MAX_LENGTH: usize = 2000;

    let ctx = dom_ctx(context)?;
    let kind = match &*to_rust_string(args.get_or_undefined(0), context)? {
        "confirm" => PageDialogKind::Confirm,
        "prompt" => PageDialogKind::Prompt {
            value: to_rust_string(args.get_or_undefined(2), context)?,
        },
        _ => PageDialogKind::Alert,
    };
    let mut message = to_rust_string(args.get_or_undefined(1), context)?;
    if let Some((end, _)) = message.char_indices().nth(MAX_LENGTH) {
        message.truncate(end);
        message.push('…');
    }
    let refused = match kind {
        PageDialogKind::Alert => JsValue::undefined(),
        PageDialogKind::Confirm => false.into(),
        PageDialogKind::Prompt { .. } => JsValue::null(),
    };
    let is_allowed = ctx
        .doc
        .borrow()
        .frame()
        .is_none_or(|frame| frame.sandbox.allows_modals);
    if !is_allowed {
        return Ok(refused);
    }
    {
        let mut state = ctx.state.borrow_mut();
        state.dialogs += 1;
        if state.dialogs > MAX_DIALOGS {
            return Ok(refused);
        }
    }

    let origin = match &ctx.frame.origin {
        url::Origin::Opaque(_) => "This page".to_string(),
        origin => origin.ascii_serialization(),
    };
    let dialog = PageDialog {
        title: format!("{origin} says"),
        message,
        kind,
    };
    let shell = Arc::clone(&ctx.doc.borrow().shell_provider);
    Ok(match (shell.show_page_dialog(&dialog), dialog.kind) {
        (Some(_), PageDialogKind::Confirm) => true.into(),
        (Some(text), PageDialogKind::Prompt { .. }) => js_str(&text),
        _ => refused,
    })
}

/// Pointer capture: `(element, "set" | "release" | "has", pointerId)`
fn capture(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node_id = this_node_id(args.get_or_undefined(0))?;
    let what = to_rust_string(args.get_or_undefined(1), context)?;
    let id = args.get_or_undefined(2).to_i32(context)?;
    let Some(pointer) = BlitzPointerId::from_i32(id) else {
        if what == "has" {
            return Ok(false.into());
        }
        let message = "there is no such pointer";
        return Err(dom_exception(context, "NotFoundError", message));
    };
    let mut doc = ctx.doc.borrow_mut();
    match &*what {
        "set" => {
            doc.set_pointer_capture(node_id, pointer);
        }
        "release" => {
            if doc.has_pointer_capture(node_id, pointer) {
                doc.release_pointer_capture(pointer, Some(node_id));
            }
        }
        _ => return Ok(doc.has_pointer_capture(node_id, pointer).into()),
    }
    Ok(JsValue::undefined())
}

fn image_state(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node_id = this_node_id(args.get_or_undefined(0))?;
    let values: [JsValue; 4] = {
        let doc = ctx.doc.borrow();
        let (is_complete, width, height, url) = doc.image_state(node_id);
        [
            is_complete.into(),
            JsValue::from(f64::from(width.round())),
            JsValue::from(f64::from(height.round())),
            js_str(url.unwrap_or_default()),
        ]
    };
    Ok(JsArray::from_iter(values, context).into())
}
