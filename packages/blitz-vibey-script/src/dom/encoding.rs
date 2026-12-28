//! What `bootstrap/encoding.js` is built on

use boa_engine::object::JsObject;
use boa_engine::object::builtins::JsArrayBuffer;
use boa_engine::{
    Context, Finalize, JsArgs, JsData, JsNativeError, JsResult, JsString, JsValue, Trace,
};
use encoding_rs::{Decoder, DecoderResult, Encoding};

use super::{NativeFnPtr, js_str, to_rust_string};

/// The functions that the bootstrap script gets, in this order
pub(crate) const FUNCTIONS: &[NativeFnPtr] = &[name, new_decoder, decode];

#[derive(Trace, Finalize, JsData)]
struct DecoderRef {
    #[unsafe_ignore_trace]
    decoder: Decoder,
}

fn encoding(label: &JsValue, context: &mut Context) -> JsResult<Option<&'static Encoding>> {
    let label = to_rust_string(label, context)?;
    // `replacement` is only for documents.
    Ok(Encoding::for_label_no_replacement(label.as_bytes()))
}

/// `(label)`: the name of the encoding, or `null`
fn name(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let encoding = encoding(args.get_or_undefined(0), context)?;
    Ok(encoding.map_or(JsValue::null(), |it| {
        js_str(&it.name().to_ascii_lowercase())
    }))
}

/// `(label, ignoreBOM)`
fn new_decoder(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let encoding = encoding(args.get_or_undefined(0), context)?.unwrap_or(encoding_rs::UTF_8);
    let decoder = match args.get_or_undefined(1).to_boolean() {
        true => encoding.new_decoder_without_bom_handling(),
        false => encoding.new_decoder_with_bom_removal(),
    };
    Ok(JsObject::from_proto_and_data(None, DecoderRef { decoder }).into())
}

/// `(decoder, buffer, offset, length, isLast, isFatal)`: a string, or `null` if the bytes are
/// invalid and `isFatal`
fn decode(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let object = args.get_or_undefined(0).to_object(context)?;
    let offset = args.get_or_undefined(2).to_number(context)? as usize;
    let length = args.get_or_undefined(3).to_number(context)? as usize;
    let is_last = args.get_or_undefined(4).to_boolean();
    let is_fatal = args.get_or_undefined(5).to_boolean();
    let mut decoder = object
        .downcast_mut::<DecoderRef>()
        .ok_or_else(|| JsNativeError::typ().with_message("this isn't a decoder"))?;
    let decoder = &mut decoder.decoder;
    let buffer = match args.get_or_undefined(1).as_object() {
        Some(buffer) => Some(JsArrayBuffer::from_object(buffer)?),
        None => None,
    };
    let data = buffer.as_ref().and_then(|buffer| buffer.data());
    let bytes = data.as_deref().unwrap_or_default();
    let end = offset.saturating_add(length).min(bytes.len());
    let bytes = bytes.get(offset..end).unwrap_or_default();

    let too_long = || JsNativeError::range().with_message("the text is too long");
    let capacity = decoder.max_utf16_buffer_length(bytes.len());
    let mut units = vec![0; capacity.ok_or_else(too_long)?];
    let written = if is_fatal {
        let (result, _, written) =
            decoder.decode_to_utf16_without_replacement(bytes, &mut units, is_last);
        if matches!(result, DecoderResult::Malformed(..)) {
            return Ok(JsValue::null());
        }
        written
    } else {
        let (_, _, written, _) = decoder.decode_to_utf16(bytes, &mut units, is_last);
        written
    };
    Ok(JsString::from(&units[..written]).into())
}
