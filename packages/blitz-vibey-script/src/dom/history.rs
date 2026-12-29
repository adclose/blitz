//! What `bootstrap/frames.js` needs for `history`

use std::sync::Arc;

use boa_engine::object::builtins::JsArray;
use boa_engine::{Context, JsArgs, JsResult, JsString, JsValue};

use super::{NativeFnPtr, dom_ctx, to_rust_string};
use crate::history::{HistoryEntry, SessionHistory};
use crate::runtime::{ScriptRuntime, report_js_error};

pub(crate) const FUNCTIONS: &[NativeFnPtr] = &[current, add, go, length, set_callback];

fn history(context: &mut Context) -> JsResult<Option<Arc<dyn SessionHistory>>> {
    Ok(dom_ctx(context)?.state.borrow().history.clone())
}

fn entry_to_js(entry: HistoryEntry, context: &mut Context) -> JsValue {
    let state = entry.state.as_deref().map(JsString::from);
    let values: [JsValue; 3] = [
        JsString::from(entry.url.as_str()).into(),
        state.map_or(JsValue::null(), JsValue::from),
        JsValue::from(entry.key as f64),
    ];
    JsArray::from_iter(values, context).into()
}

/// The current entry: `[url, state, key]`, with the state as JSON
fn current(_: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let entry = history(context)?.and_then(|history| history.current());
    Ok(entry.map_or(JsValue::null(), |entry| entry_to_js(entry, context)))
}

/// `(url, state, replace)`. Returns the key of the new entry.
fn add(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let url = to_rust_string(args.get_or_undefined(0), context)?;
    let state = args.get_or_undefined(1);
    let state = match state.is_null_or_undefined() {
        true => None,
        false => Some(to_rust_string(state, context)?),
    };
    let replace = args.get_or_undefined(2).to_boolean();
    let (Some(history), Ok(url)) = (history(context)?, url::Url::parse(&url)) else {
        return Ok(JsValue::from(0));
    };
    let entry = HistoryEntry::new(url, state);
    let key = entry.key;
    history.add(entry, replace);
    Ok(JsValue::from(key as f64))
}

fn go(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let delta = args.get_or_undefined(0).to_i32(context)?;
    if let Some(history) = history(context)? {
        history.go(delta);
    }
    Ok(JsValue::undefined())
}

fn length(_: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let length = history(context)?.map_or(1, |history| history.len().max(1));
    Ok(JsValue::from(length as u32))
}

fn set_callback(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    ctx.state.borrow_mut().history_callback = args.get_or_undefined(0).as_object();
    Ok(JsValue::undefined())
}

impl ScriptRuntime {
    /// Show the entry of the history that the user or a script goes to. Returns whether there was
    /// one.
    pub fn report_history(&mut self) -> bool {
        let (entries, callback) = {
            let state = self.ctx.state.borrow();
            let entries = state.history_inbox.as_ref().map(|inbox| inbox.take());
            (entries.unwrap_or_default(), state.history_callback.clone())
        };
        let (Some(callback), false) = (callback, entries.is_empty()) else {
            return false;
        };
        for entry in entries {
            let context = &mut self.context;
            let entry = entry_to_js(entry, context);
            if let Err(error) = callback.call(&JsValue::undefined(), &[entry], context) {
                report_js_error(&self.ctx, &mut self.context, "popstate event", &error);
            }
            self.run_jobs("popstate event");
        }
        true
    }

    /// Follow the links to other parts of the document that the user has clicked, and run the
    /// scripts in links.
    pub fn go_to_clicked_fragments(&mut self) {
        let urls = self.ctx.doc.borrow_mut().take_clicked_fragments();
        for url in urls {
            if url.scheme() == "javascript" {
                if self.ctx.frame.allows_scripts {
                    let code =
                        percent_encoding::percent_decode_str(&url[url::Position::BeforePath..]);
                    let code = code.decode_utf8_lossy();
                    let policies = std::sync::Arc::clone(self.ctx.doc.borrow().policies());
                    let kind = blitz_dom::csp::InlineKind::ScriptUrl;
                    let whole = format!("javascript:{code}");
                    if policies.allows_inline(kind, &whole, None, None) {
                        self.eval(&code, "javascript: link");
                    }
                }
                continue;
            }
            let url = JsString::from(url.as_str()).into();
            let name = "__blitz_go_to_fragment";
            if let Err(error) = super::call_js_helper(name, &[url], &mut self.context) {
                report_js_error(&self.ctx, &mut self.context, "link", &error);
            }
            self.run_jobs("link");
        }
    }
}
