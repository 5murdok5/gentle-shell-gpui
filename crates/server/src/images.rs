//! A session's large images, kept out of the history sent to clients.
//!
//! A conversation stores screenshots inline as base64 (`{"type":"image",
//! "data":…,"mimeType":…}`), so a long one easily outgrows the longest line
//! a connection carries. Before a history goes out (an attach's `snapshot`,
//! a `get_messages` answer), each image over [`INLINE_LIMIT`] becomes
//! `{"type":"image","mimeType":…,"ref":…}` and its bytes stay here, for the
//! client to fetch one at a time with `get_image`.

use std::collections::HashMap;
use std::sync::Arc;

use serde_json::{Value, json};

/// Base64 bytes an image may have and still travel inside a history.
pub const INLINE_LIMIT: usize = 256 * 1024;

/// The images taken out of the last history sent, by reference.
#[derive(Debug, Default)]
pub struct Images {
    by_ref: HashMap<String, (String, Arc<str>)>,
}

impl Images {
    /// Take every image over [`INLINE_LIMIT`] out of `messages`, leaving a
    /// reference in its place: what they were, by reference.
    pub fn detach(messages: &mut Value) -> Self {
        let mut images = Self::default();
        images.walk(messages);
        images
    }

    fn walk(&mut self, value: &mut Value) {
        match value {
            Value::Array(items) => items.iter_mut().for_each(|item| self.walk(item)),
            Value::Object(fields) => {
                let large = fields.get("type").is_some_and(|kind| kind == "image")
                    && fields
                        .get("data")
                        .and_then(Value::as_str)
                        .is_some_and(|data| data.len() > INLINE_LIMIT);
                if !large {
                    fields.values_mut().for_each(|field| self.walk(field));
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
                let reference = reference(&data);
                fields.insert("ref".into(), Value::String(reference.clone()));
                self.by_ref
                    .entry(reference)
                    .or_insert_with(|| (mime_type, data.into()));
            }
            _ => {}
        }
    }

    /// The image `reference` names, as `get_image` answers it.
    pub fn get(&self, reference: &str) -> Option<Value> {
        let (mime_type, data) = self.by_ref.get(reference)?;
        Some(json!({"mimeType": mime_type, "data": &**data}))
    }
}

/// What names `data` among a session's images: its hash and length.
fn reference(data: &str) -> String {
    use std::hash::{DefaultHasher, Hash as _, Hasher as _};
    let mut hasher = DefaultHasher::new();
    data.hash(&mut hasher);
    format!("{:016x}-{}", hasher.finish(), data.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image(len: usize) -> Value {
        json!({"type": "image", "mimeType": "image/png", "data": "A".repeat(len)})
    }

    #[test]
    fn large_images_leave_the_history_and_can_be_fetched_by_reference() {
        let big = image(INLINE_LIMIT + 1);
        let small = image(16);
        let mut messages = json!([
            {"role": "user", "content": [{"type": "text", "text": "look"}, big.clone()]},
            {"role": "toolResult", "content": [small.clone(), big.clone()]},
        ]);
        let images = Images::detach(&mut messages);

        let user_image = &messages[0]["content"][1];
        assert_eq!(user_image["type"], "image");
        assert_eq!(user_image["mimeType"], "image/png");
        assert!(user_image.get("data").is_none());
        let reference = user_image["ref"].as_str().expect("a reference");
        // The same bytes twice are one image, under one reference.
        assert_eq!(messages[1]["content"][1]["ref"], reference);
        // A small image stays inline.
        assert_eq!(messages[1]["content"][0], small);
        assert_eq!(messages[0]["content"][0]["text"], "look");

        assert_eq!(
            images.get(reference),
            Some(json!({"mimeType": "image/png", "data": big["data"]}))
        );
        assert_eq!(images.get("missing"), None);
    }

    #[test]
    fn a_history_without_large_images_is_left_as_it_is() {
        let original = json!([{"role": "user", "content": [image(INLINE_LIMIT)]}]);
        let mut messages = original.clone();
        let images = Images::detach(&mut messages);
        assert_eq!(messages, original);
        assert!(images.by_ref.is_empty());
    }
}
