//! Immutable attachment-local history. Only the index stays resident. The
//! backing file has no reopenable name and dies with the last open handle.
use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::io::{Read as _, Seek as _, SeekFrom, Write as _};
use std::sync::{Arc, Mutex};

use anyhow::{Result, ensure};
use pi_rpc::remote::relay;
use serde_json::{Value, json};

const COUNT: usize = 50;
const BYTES: usize = 1024 * 1024;
const CHUNK: usize = 64 * 1024;
const IMAGE_WINDOW: usize = 64;

#[derive(Clone, Default)]
pub struct History(Arc<Mutex<Current>>);

#[derive(Default)]
struct Current {
    serial: u64,
    book: Option<Book>,
}

impl History {
    /// A snapshot uses the attachment serial; later get_messages requests
    /// use increasing serials. A late reply cannot expire newer cursors.
    pub fn refresh(&self, serial: u64, data: &mut Value) -> Result<(), &'static str> {
        let mut current = self.0.lock().unwrap();
        if serial <= current.serial {
            return Err("history refresh superseded");
        }
        current.serial = serial;
        if let Some(messages) = data["messages"].as_array() {
            match Book::new(messages) {
                Ok(Some(mut book)) => {
                    let Ok(mut newest) = book.page(0) else {
                        data["historyError"] = json!("paging_unavailable");
                        return Ok(());
                    };
                    data["messages"] = newest["messages"].take();
                    data["historyPage"] = newest["historyPage"].take();
                    current.book = Some(book);
                }
                Ok(None) => current.book = None,
                Err(_) => data["historyError"] = json!("paging_unavailable"),
            }
        }
        Ok(())
    }

    pub fn read(&self, command: &Value) -> Option<Value> {
        let mut current = self.0.lock().unwrap();
        let book = current.book.as_mut()?;
        match command["type"].as_str()? {
            "get_history_page" => {
                let (generation, index) = command["cursor"].as_str()?.split_once(':')?;
                if generation != book.generation {
                    return None;
                }
                book.page(index.parse().ok()?).ok()
            }
            "get_image" => {
                let &(position, len) = book.images.get(command["ref"].as_str()?)?;
                book.file.seek(SeekFrom::Start(position)).ok()?;
                let mut bytes = vec![0; len];
                book.file.read_exact(&mut bytes).ok()?;
                serde_json::from_slice(&bytes).ok()
            }
            "get_history_chunk" => book
                .chunk(command["ref"].as_str()?, command["offset"].as_u64()?)
                .ok(),
            _ => None,
        }
    }
}

struct Page {
    start: usize,
    position: u64,
    len: usize,
}

struct Fragment {
    position: u64,
    // Includes an end sentinel, never accepted as a start.
    offsets: Vec<u64>,
    text_bytes: u64,
    image_windows: Vec<(u64, usize)>,
}

struct Book {
    file: File,
    generation: String,
    total: usize,
    pages: Vec<Page>, // newest first, messages within a page oldest first
    fragments: HashMap<String, Fragment>,
    images: HashMap<String, (u64, usize)>,
}

/// Preserve unknown blocks as JSON, but never render embedded image bytes as text.
fn readable_json(value: &Value) -> Result<String> {
    fn strip_images(value: &mut Value) {
        match value {
            Value::Array(items) => items.iter_mut().for_each(strip_images),
            Value::Object(fields) => {
                if fields.get("type").is_some_and(|kind| kind == "image") {
                    fields.remove("data");
                }
                fields.values_mut().for_each(strip_images);
            }
            _ => {}
        }
    }
    let mut copy = value.clone();
    strip_images(&mut copy);
    Ok(serde_json::to_string(&copy)?)
}

impl Book {
    fn new(messages: &[Value]) -> Result<Option<Self>> {
        let total = messages.len();
        if total <= COUNT && relay::compact_len(messages, BYTES).is_some() {
            return Ok(None);
        }
        let mut book = Self {
            file: temporary()?,
            generation: crate::local::token()?,
            total,
            pages: Vec::new(),
            fragments: HashMap::new(),
            images: HashMap::new(),
        };
        let mut end = total;
        while end > 0 {
            let mut start = end;
            let mut remaining = BYTES - 2; // []
            while start > 0 && end - start < COUNT {
                let Some(size) = relay::compact_len(&messages[start - 1], remaining) else {
                    break;
                };
                start -= 1;
                remaining = (remaining - size).saturating_sub(1); // comma
            }
            let bytes = if start == end {
                start -= 1;
                let placeholder = book.fragment(&messages[start])?;
                let bytes = serde_json::to_vec(&[placeholder])?;
                ensure!(bytes.len() <= BYTES, "history metadata too large");
                bytes
            } else {
                serde_json::to_vec(&messages[start..end])?
            };
            let position = book.file.stream_position()?;
            book.file.write_all(&bytes)?;
            book.pages.push(Page {
                start,
                position,
                len: bytes.len(),
            });
            end = start;
        }
        Ok(Some(book))
    }

    fn fragment(&mut self, message: &Value) -> Result<Value> {
        let reference = format!("{}:f{}", self.generation, self.fragments.len());
        let content = message.get("content").unwrap_or(&message["output"]);
        let mut images = Vec::new();
        let mut window_bytes = 2; // JSON array brackets
        let mut image_windows = Vec::new();
        for block in content
            .as_array()
            .into_iter()
            .flatten()
            .filter(|b| b["type"] == "image")
        {
            let key = if block["data"].is_string() {
                let key = format!("history:{}:{}", self.generation, self.images.len());
                let bytes = serde_json::to_vec(block)?;
                let location = (self.file.stream_position()?, bytes.len());
                self.images.insert(key.clone(), location);
                self.file.write_all(&bytes)?;
                key
            } else if let Some(key) = block["ref"].as_str() {
                key.to_owned()
            } else {
                continue;
            };
            // Keep opaque references intact. Split on serialized bytes as well
            // as count, since escaped external keys can dwarf host keys.
            let mime = block["mimeType"].as_str();
            let image = json!({"type":"image","mimeType":mime,"ref":key});
            let size = relay::compact_len(&image, CHUNK - 2)
                .ok_or_else(|| anyhow::anyhow!("history image reference exceeds chunk limit"))?;
            if images.len() == IMAGE_WINDOW
                || window_bytes + size + usize::from(!images.is_empty()) > CHUNK
            {
                image_windows.push(self.write_images(&images)?);
                images.clear();
                window_bytes = 2;
            }
            window_bytes += size + usize::from(!images.is_empty());
            images.push(image);
        }
        if !image_windows.is_empty() {
            image_windows.push(self.write_images(&images)?);
            images.clear();
        }
        let position = self.file.stream_position()?;
        let text = match content.as_str().filter(|s| !s.is_empty()) {
            Some(text) => std::borrow::Cow::Borrowed(text),
            None => {
                let mut text = String::new();
                for block in content.as_array().into_iter().flatten() {
                    if block["type"] == "image" {
                        continue;
                    }
                    if !text.is_empty() {
                        text.push('\n');
                    }
                    let plain = match block["type"].as_str() {
                        Some("text") => block["text"].as_str(),
                        Some("thinking") => block["thinking"].as_str(),
                        _ => block.as_str(),
                    };
                    if let Some(plain) = plain {
                        text.push_str(plain);
                    } else {
                        text.push_str(&readable_json(block)?);
                    }
                }
                if text.is_empty() && !images.is_empty() {
                    image_windows.push(self.write_images(&images)?);
                    images.clear();
                }
                if text.is_empty() && image_windows.is_empty() {
                    text = readable_json(message)?;
                }
                std::borrow::Cow::Owned(text)
            }
        };
        self.file.write_all(text.as_bytes())?;
        let mut offsets = vec![0];
        let mut offset = 0;
        while offset < text.len() {
            offset = text.floor_char_boundary((offset + CHUNK).min(text.len()));
            offsets.push(offset as u64);
        }
        // Pair each image window with a text chunk. Beyond EOF, one logical
        // offset per remaining window keeps both directions independently seekable.
        let tail = image_windows.len().saturating_sub(offsets.len() - 1);
        offsets.extend((1..=tail).map(|i| (text.len() + i) as u64));
        let last = offsets[offsets.len() - 2];
        self.fragments.insert(
            reference.clone(),
            Fragment {
                position,
                offsets,
                text_bytes: text.len() as u64,
                image_windows,
            },
        );
        let role = message["role"].as_str().unwrap_or("user");
        let mut placeholder = json!({"role":role,"content":"…","historyRef":reference,
            "toolCallId":message["toolCallId"],"toolName":message["toolName"],"isError":message["isError"],
            "customType":message["customType"],"display":message["display"],
            "command":message["command"],"exitCode":message["exitCode"],
            "historyBytes":text.len(),"historyLast":last});
        if tail > 0 {
            placeholder["historyImageTail"] = json!(tail);
        }
        if !images.is_empty() {
            placeholder["historyImages"] = Value::Array(images);
        }
        Ok(placeholder)
    }

    fn write_images(&mut self, images: &[Value]) -> Result<(u64, usize)> {
        let bytes = serde_json::to_vec(images)?;
        ensure!(bytes.len() <= CHUNK, "history image window too large");
        let position = self.file.stream_position()?;
        self.file.write_all(&bytes)?;
        Ok((position, bytes.len()))
    }

    fn page(&mut self, index: usize) -> Result<Value> {
        let page = self
            .pages
            .get(index)
            .ok_or_else(|| anyhow::anyhow!("unknown history page"))?;
        let mut bytes = vec![0; page.len];
        self.file.seek(SeekFrom::Start(page.position))?;
        self.file.read_exact(&mut bytes)?;
        let cursor = |i: usize| format!("{}:{i}", self.generation);
        let mut data = json!({"historyPage":{"generation":self.generation,"start":page.start,"total":self.total,
            "before":(index+1<self.pages.len()).then(||cursor(index+1)),"after":index.checked_sub(1).map(cursor)}});
        data["messages"] = serde_json::from_slice(&bytes)?;
        Ok(data)
    }

    fn chunk(&mut self, reference: &str, start: u64) -> Result<Value> {
        let fragment = self
            .fragments
            .get(reference)
            .ok_or_else(|| anyhow::anyhow!("unknown history fragment"))?;
        let offsets = &fragment.offsets;
        let index = offsets
            .binary_search(&start)
            .map_err(|_| anyhow::anyhow!("invalid fragment start"))?;
        ensure!(index + 1 < offsets.len(), "past end of fragment");
        let end = offsets[index + 1];
        let mut bytes = vec![0; (end.min(fragment.text_bytes).saturating_sub(start)) as usize];
        if !bytes.is_empty() {
            self.file.seek(SeekFrom::Start(fragment.position + start))?;
            self.file.read_exact(&mut bytes)?;
        }
        let mut data = json!({"text":String::from_utf8(bytes)?,"start":start,"next":(index+2<offsets.len()).then_some(end),"previous":index.checked_sub(1).map(|i|offsets[i])});
        if let Some(&(position, len)) = fragment.image_windows.get(index) {
            let mut bytes = vec![0; len];
            self.file.seek(SeekFrom::Start(position))?;
            self.file.read_exact(&mut bytes)?;
            data["historyImages"] = serde_json::from_slice(&bytes)?;
        }
        Ok(data)
    }
}

fn temporary() -> Result<File> {
    let path = std::env::temp_dir().join(format!("gss-history-{}", crate::local::token()?));
    let mut options = OpenOptions::new();
    options.read(true).write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt as _;
        options.share_mode(0).custom_flags(0x04000000); // FILE_FLAG_DELETE_ON_CLOSE
    }
    let file = options.open(&path)?;
    #[cfg(unix)]
    std::fs::remove_file(path)?;
    Ok(file)
}
