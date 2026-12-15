//! A session's large images, kept out of the history sent to clients.
//!
//! Before a history goes out (an attach's `snapshot`, a `get_messages`
//! answer), each image over [`INLINE_LIMIT`] becomes a reference
//! ([`pi_rpc::remote::images`]) and its bytes stay here, for the client to
//! fetch one at a time with `get_image`. What is kept is bounded by
//! [`KEPT_BYTES`]; an image no longer kept is still in the session's
//! conversation file, which [`FileIndex`] reads it from.

use std::collections::{HashMap, VecDeque};
use std::io::{BufRead as _, BufReader, Read as _, Seek as _, SeekFrom};
use std::sync::Arc;

#[cfg(test)]
use pi_rpc::remote::images::INLINE_LIMIT;
use pi_rpc::remote::images::by_reference;
use serde_json::{Value, json};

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
        by_reference(messages, &mut |name, mime_type, data| {
            images.insert(name, mime_type, data.into());
        });
        images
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

/// Where each large image of a session's conversation file is: the line
/// that holds it, by reference. The file is read once, then only from where
/// the last read ended (it is only ever appended to); one image is then one
/// line read.
#[derive(Debug, Default)]
pub struct FileIndex {
    path: Option<String>,
    /// Bytes of the file read so far: up to the last whole line.
    read: u64,
    /// Each reference's line: where it starts, and its length.
    lines: HashMap<String, (u64, usize)>,
}

impl FileIndex {
    /// The image `reference` names in the conversation file at `path`, as
    /// `get_image` answers it; `None` when the file has no such image.
    pub fn find(&mut self, path: &str, reference: &str) -> std::io::Result<Option<Value>> {
        let mut file = std::fs::File::open(path)?;
        let length = file.metadata()?.len();
        // Another file, or this one written anew: read from the start.
        if self.path.as_deref() != Some(path) || length < self.read {
            *self = Self {
                path: Some(path.into()),
                ..Self::default()
            };
        }
        if !self.lines.contains_key(reference) {
            self.read_more(&mut file)?;
        }
        let Some(&(start, len)) = self.lines.get(reference) else {
            return Ok(None);
        };
        let mut line = vec![0; len];
        file.seek(SeekFrom::Start(start))?;
        file.read_exact(&mut line)?;
        let Ok(mut entry) = serde_json::from_slice::<Value>(&line) else {
            return Ok(None);
        };
        Ok(Images::detach(&mut entry).get(reference))
    }

    fn read_more(&mut self, file: &mut std::fs::File) -> std::io::Result<()> {
        file.seek(SeekFrom::Start(self.read))?;
        let mut reader = BufReader::new(file);
        let mut line = Vec::new();
        loop {
            line.clear();
            let len = reader.read_until(b'\n', &mut line)?;
            // A line still being written is read once it ends.
            if len == 0 || line.last() != Some(&b'\n') {
                return Ok(());
            }
            let start = self.read;
            self.read += len as u64;
            if !contains(&line, b"\"image\"") {
                continue;
            }
            let Ok(mut entry) = serde_json::from_slice::<Value>(&line) else {
                continue;
            };
            by_reference(&mut entry, &mut |name, _, _| {
                self.lines.entry(name).or_insert((start, len));
            });
        }
    }
}

/// Whether `image`, as `get_image` answers it, fits in one line of a
/// connection with room to spare: one that doesn't would close it for
/// every session it carries.
pub fn sendable(image: &Value) -> bool {
    let len = image["data"].as_str().map_or(0, str::len);
    len < pi_rpc::remote::LINE_LIMIT - 64 * 1024
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack
        .windows(needle.len())
        .any(|window| window == needle)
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

    fn line(content: Value) -> String {
        format!(
            "{}\n",
            json!({"type": "message", "message": {"role": "user", "content": [content]}})
        )
    }

    fn reference_of(image: &Value) -> String {
        let mut history = json!([image]);
        Images::detach(&mut history);
        history[0]["ref"].as_str().unwrap().to_string()
    }

    #[test]
    fn an_image_no_longer_kept_is_found_in_the_session_file() {
        let dir = std::env::temp_dir().join(format!("gss-images-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("session.jsonl");
        let path = path.to_str().unwrap();
        let first = image(INLINE_LIMIT + 1);
        let header = json!({"type": "session", "version": 3, "id": "s"});
        std::fs::write(
            path,
            format!("{header}\n{}{}", line(image(16)), line(first.clone())),
        )
        .unwrap();
        let mut index = FileIndex::default();
        let found = index.find(path, &reference_of(&first)).unwrap();
        assert_eq!(
            found,
            Some(json!({"mimeType": "image/png", "data": first["data"]}))
        );
        assert_eq!(index.find(path, "0000000000000000-12").unwrap(), None);

        // An image written after the file was read is found too, and a line
        // still being written waits until it ends.
        let second = image(INLINE_LIMIT + 2);
        let more = line(second.clone());
        let mut file = std::fs::OpenOptions::new().append(true).open(path).unwrap();
        std::io::Write::write_all(&mut file, &more.as_bytes()[..more.len() - 1]).unwrap();
        assert_eq!(index.find(path, &reference_of(&second)).unwrap(), None);
        std::io::Write::write_all(&mut file, b"\n").unwrap();
        let found = index.find(path, &reference_of(&second)).unwrap();
        assert_eq!(found.unwrap()["data"], second["data"]);
        // The earlier one is still one line away.
        assert!(index.find(path, &reference_of(&first)).unwrap().is_some());

        // A file that can't be read is an error, not a missing image.
        assert!(index.find(dir.join("gone").to_str().unwrap(), "x").is_err());
        drop(file);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn an_image_too_long_for_one_line_is_not_sent() {
        let fits = json!({"mimeType": "image/png", "data": "A".repeat(1024)});
        assert!(sendable(&fits));
        let line = pi_rpc::remote::LINE_LIMIT;
        let too_long = json!({"mimeType": "image/png", "data": "A".repeat(line)});
        assert!(!sendable(&too_long));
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
