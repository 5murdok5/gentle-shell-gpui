//! Large images in a history, by reference.
//!
//! A conversation stores screenshots inline as base64 (`{"type":"image",
//! "data":…,"mimeType":…}`), so a long one easily outgrows the longest line
//! a connection carries. A server sends each image over [`INLINE_LIMIT`] as
//! `{"type":"image","mimeType":…,"ref":…}` instead, for the client to fetch
//! with `get_image`; [`by_reference`] makes that change, so a client can
//! also tell a history it read inline from the same one sent by reference.

use serde_json::Value;

/// Base64 bytes an image may have and still travel inside a history.
pub const INLINE_LIMIT: usize = 256 * 1024;

/// Replace every image over [`INLINE_LIMIT`] in `value` with its reference,
/// handing `taken` each one's reference, MIME type and data.
pub fn by_reference(value: &mut Value, taken: &mut impl FnMut(String, String, String)) {
    match value {
        Value::Array(items) => items.iter_mut().for_each(|item| by_reference(item, taken)),
        Value::Object(fields) => {
            let large = fields.get("type").is_some_and(|kind| kind == "image")
                && fields
                    .get("data")
                    .and_then(Value::as_str)
                    .is_some_and(|data| data.len() > INLINE_LIMIT);
            if !large {
                fields
                    .values_mut()
                    .for_each(|field| by_reference(field, taken));
                return;
            }
            let Some(Value::String(data)) = fields.remove("data") else {
                return;
            };
            let mime_type = fields
                .get("mimeType")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            let name = reference(&data);
            fields.insert("ref".into(), Value::String(name.clone()));
            taken(name, mime_type, data);
        }
        _ => {}
    }
}

/// What names `data` among a session's images: its hash and length.
pub fn reference(data: &str) -> String {
    use std::hash::{DefaultHasher, Hash as _, Hasher as _};
    let mut hasher = DefaultHasher::new();
    data.hash(&mut hasher);
    format!("{:016x}-{}", hasher.finish(), data.len())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_large_images_become_references() {
        let big = "A".repeat(INLINE_LIMIT + 1);
        let mut messages = json!([{"role": "user", "content": [
            {"type": "image", "mimeType": "image/png", "data": big},
            {"type": "image", "mimeType": "image/png", "data": "AAAA"},
        ]}]);
        let mut taken = Vec::new();
        by_reference(&mut messages, &mut |name, mime_type, data| {
            taken.push((name, mime_type, data.len()))
        });
        let name = reference(&big);
        assert_eq!(
            messages[0]["content"][0],
            json!({"type": "image", "mimeType": "image/png", "ref": name})
        );
        assert_eq!(messages[0]["content"][1]["data"], "AAAA");
        assert_eq!(taken, [(name, "image/png".to_string(), INLINE_LIMIT + 1)]);
    }
}
