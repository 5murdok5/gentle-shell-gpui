//! A session's large images, kept out of the history sent to clients.
//!
//! A conversation stores screenshots inline as base64 (`{"type":"image",
//! "data":…,"mimeType":…}`), so a long one easily outgrows the longest line
//! a connection carries. Before a history goes out (an attach's `snapshot`,
//! a `get_messages` answer), each image over [`INLINE_LIMIT`] becomes
//! `{"type":"image","mimeType":…,"ref":…}` and its bytes stay here, for the
//! client to fetch one at a time with `get_image`. What is kept is bounded
//! by [`KEPT_BYTES`]; an image no longer kept is still in the session's
//! conversation file, which [`find`] reads it from.

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;

use serde_json::{Value, json};

/// Base64 bytes an image may have and still travel inside a history.
pub const INLINE_LIMIT: usize = 256 * 1024;

/// Base64 bytes of the images a session keeps in memory, at most.
pub const KEPT_BYTES: usize = 64 * 1024 * 1024;

/// The images taken out of the histories sent, by reference, oldest first.
#[derive(Debug, Default)]
pub struct Images {
    by_ref: HashMap<String, (String, Arc<str>)>,
    order: VecDeque<String>,
    bytes: usize,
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
                self.insert(reference, mime_type, data.into());
            }
            _ => {}
        }
    }

    fn insert(&mut self, reference: String, mime_type: String, data: Arc<str>) {
        if self.by_ref.contains_key(&reference) {
            return;
        }
        self.bytes += data.len();
        self.order.push_back(reference.clone());
        self.by_ref.insert(reference, (mime_type, data));
    }

    /// Keep `newer`'s images too, the oldest going past [`KEPT_BYTES`].
    pub fn absorb(&mut self, newer: Self) {
        let Self {
            mut by_ref, order, ..
        } = newer;
        for reference in order {
            if let Some((mime_type, data)) = by_ref.remove(&reference) {
                self.insert(reference, mime_type, data);
            }
        }
        while self.bytes > KEPT_BYTES
            && let Some(oldest) = self.order.pop_front()
        {
            if let Some((_, data)) = self.by_ref.remove(&oldest) {
                self.bytes -= data.len();
            }
        }
    }

    /// The image `reference` names, as `get_image` answers it.
    pub fn get(&self, reference: &str) -> Option<Value> {
        let (mime_type, data) = self.by_ref.get(reference)?;
        Some(json!({"mimeType": mime_type, "data": &**data}))
    }
}

/// The image `reference` names in `text`, a session's conversation file, as
/// `get_image` answers it.
pub fn find(text: &str, reference: &str) -> Option<Value> {
    text.lines()
        .filter(|line| line.contains("\"image\""))
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .find_map(|mut entry| {
            let images = Images::detach(&mut entry);
            images.get(reference)
        })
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
    fn a_later_history_keeps_the_images_an_earlier_one_sent() {
        let first = image(INLINE_LIMIT + 1);
        let second = image(INLINE_LIMIT + 2);
        let mut kept = Images::default();
        let mut earlier = json!([{"role": "user", "content": [first.clone()]}]);
        kept.absorb(Images::detach(&mut earlier));
        // Compacted: the first image is no longer in the history.
        let mut later = json!([{"role": "user", "content": [second.clone()]}]);
        kept.absorb(Images::detach(&mut later));
        let reference = earlier[0]["content"][0]["ref"].as_str().unwrap();
        assert_eq!(kept.get(reference).unwrap()["data"], first["data"]);
        let reference = later[0]["content"][0]["ref"].as_str().unwrap();
        assert_eq!(kept.get(reference).unwrap()["data"], second["data"]);
    }

    #[test]
    fn the_oldest_images_go_once_the_kept_ones_pass_the_limit() {
        let mut kept = Images::default();
        let mut references = Vec::new();
        for n in 0..=KEPT_BYTES / (INLINE_LIMIT + 1) {
            let mut history = json!([{"role": "user", "content": [image(INLINE_LIMIT + 1 + n)]}]);
            kept.absorb(Images::detach(&mut history));
            references.push(
                history[0]["content"][0]["ref"]
                    .as_str()
                    .unwrap()
                    .to_string(),
            );
        }
        assert!(kept.bytes <= KEPT_BYTES);
        assert_eq!(kept.get(&references[0]), None, "the oldest went");
        assert!(kept.get(references.last().unwrap()).is_some());
    }

    #[test]
    fn an_image_no_longer_kept_is_found_in_the_session_file() {
        let big = image(INLINE_LIMIT + 1);
        let mut history = json!([{"role": "user", "content": [big.clone()]}]);
        Images::detach(&mut history);
        let reference = history[0]["content"][0]["ref"].as_str().unwrap();
        let file = [
            json!({"type": "session", "version": 3, "id": "s"}),
            json!({"type": "message", "message": {"role": "user", "content": [image(16)]}}),
            json!({"type": "message", "message": {"role": "user", "content": [big.clone()]}}),
        ]
        .iter()
        .map(|line| format!("{line}\n"))
        .collect::<String>();
        assert_eq!(
            find(&file, reference),
            Some(json!({"mimeType": "image/png", "data": big["data"]}))
        );
        assert_eq!(find(&file, "0000000000000000-12"), None);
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
