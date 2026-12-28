//! What `bootstrap/storage.js`, `blob.js` and `crypto.js` are built on.

use std::sync::Arc;

use boa_engine::object::builtins::{JsArray, JsArrayBuffer};
use boa_engine::{Context, JsArgs, JsNativeError, JsResult, JsValue};
use url::Origin;

use super::{
    NativeFnPtr, dom_ctx, dom_exception, js_str, node_id_of_value, this_node_id, to_rust_string,
};
use crate::frames::Page;
use crate::state::DomCtx;
use crate::storage::{Changer, StorageArea};

/// The functions that the bootstrap script gets, in this order. The first argument is whether
/// `localStorage` is meant.
pub(crate) const FUNCTIONS: &[NativeFnPtr] = &[length, key, get, set, remove, clear, keys, check];

pub(crate) const BLOB_FUNCTIONS: &[NativeFnPtr] = &[
    create_object_url,
    revoke_object_url,
    selected_files,
    random_values,
    random_uuid,
    digest,
];

impl DomCtx {
    /// Whether the document isn't in a frame of another site. This doesn't know which domains
    /// belong together, so only subdomains count as the same site.
    pub fn is_first_party(&self) -> bool {
        let doc = self.doc.borrow();
        let own = &self.frame.origin;
        doc.ancestor_origins()
            .iter()
            .all(|it| is_same_site(own, it))
    }

    /// What identifies the data that this document has access to. Documents with an origin of
    /// their own have none.
    pub fn storage_key(&self) -> Option<String> {
        let frame = &self.frame;
        if !frame.origin.is_tuple() {
            if frame.is_in_frame() {
                return None;
            }
            // Files, and documents that are a part of the application
            return match &frame.base_url {
                None => Some("about:".to_string()),
                Some(url) if url.scheme() == "file" => {
                    let mut url = url.clone();
                    url.set_query(None);
                    url.set_fragment(None);
                    Some(url.to_string())
                }
                Some(_) => None,
            };
        }
        let own = frame.origin.ascii_serialization();
        if self.is_first_party() {
            return Some(own);
        }
        // Other sites could use this to recognize users, so frames have data of their own.
        let doc = self.doc.borrow();
        let top = doc.ancestor_origins().last()?;
        Some(format!("{own}^{}", top.ascii_serialization()))
    }

    /// Hear of the changes of other documents from now on.
    pub fn subscribe_to_storage(&self) {
        let mut state = self.state.borrow_mut();
        if std::mem::replace(&mut state.is_subscribed_to_storage, true) {
            return;
        }
        let inbox = Arc::clone(&state.storage_inbox);
        drop(state);
        if let Some((key, page)) = self.storage_key().zip(self.frame.page.upgrade()) {
            page.local_storage.borrow().subscribe(&key, &inbox);
            page.session_storage.borrow().subscribe(&key, &inbox);
        }
    }
}

pub(crate) fn is_same_site(a: &Origin, b: &Origin) -> bool {
    let (Origin::Tuple(scheme_a, a, _), Origin::Tuple(scheme_b, b, _)) = (a, b) else {
        return a == b;
    };
    let (a, b) = (a.to_string(), b.to_string());
    let is_within = |a: &str, b: &str| {
        let rest = a.strip_suffix(b);
        rest.is_some_and(|rest| rest.is_empty() || rest.ends_with('.'))
    };
    scheme_a == scheme_b && (is_within(&a, &b) || is_within(&b, &a))
}

fn is_local(args: &[JsValue]) -> bool {
    args.get_or_undefined(0).to_boolean()
}

fn area(args: &[JsValue], context: &mut Context) -> JsResult<(DomCtx, StorageArea)> {
    let ctx = dom_ctx(context)?;
    let is_local = is_local(args);
    let known = ctx.state.borrow().storage_areas[usize::from(is_local)].clone();
    if let Some(area) = known {
        return Ok((ctx, area));
    }
    let page = ctx.frame.page.upgrade();
    let Some((key, page)) = ctx.storage_key().zip(page) else {
        let message = "This document can't store anything";
        return Err(dom_exception(context, "SecurityError", message));
    };
    let Page {
        local_storage,
        session_storage,
        ..
    } = &*page;
    let storage = if is_local {
        local_storage
    } else {
        session_storage
    };
    let area = storage.borrow().area(&key);
    ctx.state.borrow_mut().storage_areas[usize::from(is_local)] = Some(area.clone());
    Ok((ctx, area))
}

fn with_changer<T>(ctx: &DomCtx, is_local: bool, change: impl FnOnce(&Changer<'_>) -> T) -> T {
    let (inbox, url) = {
        let state = ctx.state.borrow();
        (Arc::clone(&state.storage_inbox), state.url.clone())
    };
    change(&Changer {
        inbox: &inbox,
        url: &url,
        is_local,
    })
}

/// `(isLocal)`: throws if the document has no access
fn check(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    area(args, context)?;
    Ok(JsValue::undefined())
}

fn length(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let (_, area) = area(args, context)?;
    Ok(JsValue::from(area.len() as f64))
}

/// `(isLocal, index)`
fn key(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let (_, area) = area(args, context)?;
    let index = args.get_or_undefined(1).to_u32(context)?;
    Ok(area.key(index as usize).map_or(JsValue::null(), Into::into))
}

/// `(isLocal)`: an array
fn keys(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let (_, area) = area(args, context)?;
    let keys: Vec<JsValue> = area.keys().into_iter().map(JsValue::from).collect();
    Ok(JsArray::from_iter(keys, context).into())
}

/// `(isLocal, key)`: the value, or `null`
fn get(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let (_, area) = area(args, context)?;
    let key = args.get_or_undefined(1).to_string(context)?;
    Ok(area.get(&key).map_or(JsValue::null(), Into::into))
}

/// `(isLocal, key, value)`
fn set(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let (ctx, area) = area(args, context)?;
    let key = args.get_or_undefined(1).to_string(context)?;
    let value = args.get_or_undefined(2).to_string(context)?;
    let result = with_changer(&ctx, is_local(args), |by| area.set(&key, &value, by));
    if result.is_err() {
        let message = "There is no space left for this";
        return Err(dom_exception(context, "QuotaExceededError", message));
    }
    Ok(JsValue::undefined())
}

/// `(isLocal, key)`
fn remove(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let (ctx, area) = area(args, context)?;
    let key = args.get_or_undefined(1).to_string(context)?;
    with_changer(&ctx, is_local(args), |by| area.remove(&key, by));
    Ok(JsValue::undefined())
}

/// `(isLocal)`
fn clear(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let (ctx, area) = area(args, context)?;
    with_changer(&ctx, is_local(args), |by| area.clear(by));
    Ok(JsValue::undefined())
}

fn buffer_arg(value: &JsValue, context: &mut Context) -> JsResult<Vec<u8>> {
    let buffer = JsArrayBuffer::from_object(value.to_object(context)?)?;
    Ok(buffer.to_vec().unwrap_or_default())
}

fn new_buffer(bytes: Vec<u8>, context: &mut Context) -> JsResult<JsValue> {
    let block = boa_engine::object::builtins::AlignedVec::from_slice(0, &bytes);
    Ok(JsArrayBuffer::from_byte_block(block, context)?.into())
}

/// `(buffer, type)`: a URL
fn create_object_url(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let bytes = buffer_arg(args.get_or_undefined(0), context)?;
    let content_type = to_rust_string(args.get_or_undefined(1), context)?;
    let frame = &ctx.frame;
    let url = crate::blob::add(bytes, content_type, &frame.origin, frame.doc_id);
    Ok(js_str(&url))
}

/// `(url)`
fn revoke_object_url(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let url = to_rust_string(args.get_or_undefined(0), context)?;
    crate::blob::remove(&url, &ctx.frame.origin);
    Ok(JsValue::undefined())
}

/// `(input)`: `[name, lastModified, buffer, ...]` for the files that the user has selected
fn selected_files(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node_id = node_id_of_value(args.get_or_undefined(0));
    let node_id = node_id.map_or_else(|| this_node_id(&JsValue::undefined()), Ok)?;
    let paths = ctx.doc.borrow().selected_files(node_id);
    let mut values = Vec::new();
    for path in paths {
        let Ok(bytes) = std::fs::read(&path) else {
            continue;
        };
        let modified = std::fs::metadata(&path).and_then(|data| data.modified());
        let modified = modified
            .ok()
            .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok());
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        values.push(js_str(&name));
        values.push(JsValue::from(
            modified.map_or(0.0, |time| time.as_millis() as f64),
        ));
        values.push(new_buffer(bytes, context)?);
    }
    Ok(JsArray::from_iter(values, context).into())
}

/// `(length)`: a buffer
fn random_values(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let length = args.get_or_undefined(0).to_u32(context)?.min(65536);
    let mut bytes = vec![0; length as usize];
    crate::blob::random_bytes(&mut bytes).map_err(|error| {
        JsNativeError::error().with_message(format!("There are no random numbers: {error}"))
    })?;
    new_buffer(bytes, context)
}

fn random_uuid(_: &JsValue, _: &[JsValue], _: &mut Context) -> JsResult<JsValue> {
    Ok(js_str(&crate::blob::random_uuid()))
}

/// `(algorithm, buffer)`: a buffer, or `null` if the algorithm isn't known
fn digest(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    use sha2::Digest;

    let algorithm = to_rust_string(args.get_or_undefined(0), context)?;
    let bytes = buffer_arg(args.get_or_undefined(1), context)?;
    let hash = match algorithm.to_ascii_uppercase().as_str() {
        "SHA-1" => sha1::Sha1::digest(&bytes).to_vec(),
        "SHA-256" => sha2::Sha256::digest(&bytes).to_vec(),
        "SHA-384" => sha2::Sha384::digest(&bytes).to_vec(),
        "SHA-512" => sha2::Sha512::digest(&bytes).to_vec(),
        _ => return Ok(JsValue::null()),
    };
    new_buffer(hash, context)
}
