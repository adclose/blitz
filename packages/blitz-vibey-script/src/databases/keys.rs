//! The keys of `indexedDB` as bytes, which are sorted like the keys
//!
//! They start with a byte for the type, and the bytes of a key are never the start of another one.
//! So keys that follow each other are sorted by the first, then by the second.

use boa_engine::object::ObjectInitializer;
use boa_engine::object::builtins::{AlignedVec, JsArray, JsArrayBuffer, JsUint8Array};
use boa_engine::property::Attribute;
use boa_engine::{Context, JsNativeError, JsResult, JsString, JsValue, js_string};

use super::Bytes;

/// Everything ends with this, unless its length is fixed. No type and no item starts with it.
const END: u8 = 0;
const NUMBER: u8 = 1;
const DATE: u8 = 2;
const STRING: u8 = 3;
const BINARY: u8 = 4;
const ARRAY: u8 = 5;

/// How deep arrays can be nested
const MAX_DEPTH: usize = 500;

/// Small units only take a byte, which is never 0.
fn push_unit(bytes: &mut Vec<u8>, unit: u16) {
    match unit {
        0..0x7f => bytes.push(unit.to_le_bytes()[0] + 1),
        0x7f..0x407f => {
            let [high, low] = (unit - 0x7f).to_be_bytes();
            bytes.extend([0x80 | high, low]);
        }
        _ => {
            let [_, high, middle, low] = (u32::from(unit) << 2).to_be_bytes();
            bytes.extend([0xc0 | high, middle, low]);
        }
    }
}

/// `None` at the end
fn take_unit(bytes: &mut &[u8]) -> Option<u16> {
    let first = *bytes.split_off_first()?;
    match first {
        END => None,
        1..0x80 => Some(u16::from(first) - 1),
        0x80..0xc0 => {
            let low = *bytes.split_off_first()?;
            u16::from_be_bytes([first & 0x3f, low]).checked_add(0x7f)
        }
        _ => {
            let rest = bytes.split_off(..2)?;
            let bits = u32::from_be_bytes([0, first & 0x3, rest[0], rest[1]]) >> 2;
            u16::try_from(bits).ok()
        }
    }
}

fn push_number(bytes: &mut Vec<u8>, number: f64) {
    let bits = number.to_bits();
    // Larger numbers have larger bits, but for negative ones it is the other way around.
    let bits = match number.is_sign_negative() {
        true => !bits,
        false => bits | 1 << 63,
    };
    bytes.extend(bits.to_be_bytes());
}

fn take_number(bytes: &mut &[u8]) -> Option<f64> {
    let bits = u64::from_be_bytes(bytes.split_off(..8)?.try_into().ok()?);
    let is_negative = bits >> 63 == 0;
    Some(f64::from_bits(match is_negative {
        true => !bits,
        false => bits & !(1 << 63),
    }))
}

/// How long the first key in `bytes` is
pub(crate) fn len(bytes: &[u8]) -> usize {
    let mut rest = bytes;
    let mut depth = 0_usize;
    while let Some(tag) = rest.split_off_first() {
        match *tag {
            NUMBER | DATE => {
                rest = rest.get(8..).unwrap_or_default();
            }
            STRING | BINARY => while take_unit(&mut rest).is_some() {},
            ARRAY => {
                depth += 1;
                continue;
            }
            _ => depth = depth.saturating_sub(1),
        }
        if depth == 0 {
            break;
        }
    }
    bytes.len() - rest.len()
}

/// The bytes of `{ type, value }`, which is how the script has keys
pub(crate) fn from_js(key: &JsValue, context: &mut Context) -> JsResult<Bytes> {
    let mut bytes = Vec::new();
    push_key(&mut bytes, key, 0, context)?;
    Ok(bytes.into())
}

fn push_key(
    bytes: &mut Vec<u8>,
    key: &JsValue,
    depth: usize,
    context: &mut Context,
) -> JsResult<()> {
    let invalid = || JsNativeError::typ().with_message("This isn't a key");
    let object = key.as_object().ok_or_else(invalid)?;
    let kind = object.get(js_string!("type"), context)?.to_u32(context)?;
    let value = object.get(js_string!("value"), context)?;
    let kind = u8::try_from(kind).map_err(|_| invalid())?;
    bytes.push(kind);
    match kind {
        NUMBER | DATE => push_number(bytes, value.to_number(context)?),
        STRING => {
            for unit in value.to_string(context)?.iter() {
                push_unit(bytes, unit);
            }
            bytes.push(END);
        }
        BINARY => {
            let array = JsUint8Array::from_object(value.as_object().ok_or_else(invalid)?)?;
            let buffer = array.buffer(context)?;
            let buffer = JsArrayBuffer::from_object(buffer.as_object().ok_or_else(invalid)?)?;
            let data = buffer.data().ok_or_else(invalid)?;
            for byte in data.iter() {
                push_unit(bytes, u16::from(*byte));
            }
            bytes.push(END);
        }
        ARRAY if depth < MAX_DEPTH => {
            let array = JsArray::from_object(value.as_object().ok_or_else(invalid)?)?;
            for index in 0..array.length(context)? {
                let item = array.get(index, context)?;
                push_key(bytes, &item, depth + 1, context)?;
            }
            bytes.push(END);
        }
        _ => return Err(invalid().into()),
    }
    Ok(())
}

/// The opposite of [`from_js`]
pub(crate) fn to_js(mut bytes: &[u8], context: &mut Context) -> JsResult<JsValue> {
    let key = take_key(&mut bytes, 0, context)?;
    key.ok_or_else(|| {
        let error = JsNativeError::error().with_message("The database is damaged");
        error.into()
    })
}

fn take_key(bytes: &mut &[u8], depth: usize, context: &mut Context) -> JsResult<Option<JsValue>> {
    let Some(kind) = bytes.split_off_first().copied() else {
        return Ok(None);
    };
    let value = match kind {
        NUMBER | DATE => match take_number(bytes) {
            Some(number) => JsValue::from(number),
            None => return Ok(None),
        },
        STRING => {
            let units: Vec<u16> = std::iter::from_fn(|| take_unit(bytes)).collect();
            JsString::from(&units[..]).into()
        }
        BINARY => {
            let units = std::iter::from_fn(|| take_unit(bytes));
            let data: Vec<u8> = units.filter_map(|unit| u8::try_from(unit).ok()).collect();
            let buffer = JsArrayBuffer::from_byte_block(AlignedVec::from_slice(0, &data), context)?;
            JsUint8Array::from_array_buffer(buffer, context)?.into()
        }
        ARRAY if depth < MAX_DEPTH => {
            let mut items = Vec::new();
            while bytes.first().is_some_and(|tag| *tag != END) {
                let Some(item) = take_key(bytes, depth + 1, context)? else {
                    return Ok(None);
                };
                items.push(item);
            }
            bytes.split_off_first();
            JsArray::from_iter(items, context).into()
        }
        _ => return Ok(None),
    };
    let object = ObjectInitializer::new(context)
        .property(js_string!("type"), i32::from(kind), Attribute::all())
        .property(js_string!("value"), value, Attribute::all())
        .build();
    Ok(Some(object.into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn number(number: f64) -> Vec<u8> {
        let mut bytes = vec![NUMBER];
        push_number(&mut bytes, number);
        bytes
    }

    fn text(units: &[u16]) -> Vec<u8> {
        let mut bytes = vec![STRING];
        for unit in units {
            push_unit(&mut bytes, *unit);
        }
        bytes.push(END);
        bytes
    }

    fn array(items: &[Vec<u8>]) -> Vec<u8> {
        [&[ARRAY][..], &items.concat(), &[END]].concat()
    }

    #[test]
    fn bytes_are_sorted_like_keys() {
        let sorted = [
            number(f64::NEG_INFINITY),
            number(-2.5),
            number(-1.0),
            number(0.0),
            number(5e-324),
            number(1.0),
            number(1e300),
            text(&[]),
            text(&[0]),
            text(&[0, 0]),
            text(&[1]),
            text(&[0x7e]),
            text(&[0x7f]),
            text(&[0x407e, 9]),
            text(&[0x407f]),
            text(&[0xffff]),
            array(&[]),
            array(&[number(1.0)]),
            array(&[number(1.0), number(-1.0)]),
            array(&[text(&[])]),
            array(&[text(&[]), array(&[])]),
            array(&[text(&[5])]),
            array(&[array(&[])]),
        ];
        assert!(sorted.is_sorted_by(|a, b| a < b));
        for key in &sorted {
            assert_eq!(len(&[&key[..], &sorted[3]].concat()), key.len());
        }
        for unit in 0..=u16::MAX {
            let mut bytes = Vec::new();
            push_unit(&mut bytes, unit);
            assert_eq!(take_unit(&mut &bytes[..]), Some(unit));
        }
        for value in [-1.5, 0.0, 7.0, f64::INFINITY] {
            assert_eq!(take_number(&mut &number(value)[1..]), Some(value));
        }
        // Damaged keys are only wrong.
        for len_ in 0..sorted[20].len() {
            assert!(len(&sorted[20][..len_]) <= len_);
        }
    }
}
