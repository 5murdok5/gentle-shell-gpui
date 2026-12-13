//! `voice_status`, `voice_install`, `voice_start`, `voice_stop`,
//! `voice_cancel` and the `voice_update` event: local dictation through the
//! TS voice pipeline. The contract is async (spec L5): start and stop answer
//! immediately, and the recording state, failures and the one-shot transcript
//! travel in `voice_update`, so the serial Desktop session never blocks on
//! capture or decode. `error` is always a code, never a raw message; this
//! client passes codes through as strings and never interprets them. While
//! the mic is open the event also carries the one-shot live `partial` (the
//! full recognized text so far), which the composer shows above the input.

use super::{DesktopRpcError, bool_field, string_field, text_field, u64_field};
use serde_json::Value;

/// The model download's byte progress, as `voice_status` and `voice_update`
/// report it while an install runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VoiceDownload {
    pub done_bytes: u64,
    pub total_bytes: u64,
}

impl VoiceDownload {
    fn from_data(data: &Value) -> Result<Self, DesktopRpcError> {
        Ok(Self {
            done_bytes: u64_field(data, "done_bytes")?,
            total_bytes: u64_field(data, "total_bytes")?,
        })
    }
}

/// The decoded `voice_status` data and the status shape of every
/// `voice_update` payload: the backend's actual state, never an echo of a
/// request. `error` is a code (`capture_failed`, `install_failed`, …) or
/// `None`; `transcribing` is reported so a reconnect mid-decode recovers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VoiceStatus {
    pub installed: bool,
    pub installing: bool,
    pub download: Option<VoiceDownload>,
    pub recording: bool,
    pub transcribing: bool,
    pub error: Option<String>,
}

impl VoiceStatus {
    pub(super) fn from_data(data: &Value) -> Result<Self, DesktopRpcError> {
        let download = optional_object(data, "download")?
            .map(VoiceDownload::from_data)
            .transpose()?;
        let error = text_field(data, "error")?;
        if error.as_deref() == Some("") {
            return Err(DesktopRpcError::MalformedPayload(
                "error must be a non-empty code".into(),
            ));
        }
        Ok(Self {
            installed: bool_field(data, "installed")?,
            installing: bool_field(data, "installing")?,
            download,
            recording: bool_field(data, "recording")?,
            transcribing: bool_field(data, "transcribing")?,
            error,
        })
    }
}

/// The `voice_install` answer: the pinned download started in the background.
/// Progress arrives through `voice_update`, never through this response.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VoiceInstallResult {
    pub started: bool,
}

impl VoiceInstallResult {
    pub(super) fn from_data(data: &Value) -> Result<Self, DesktopRpcError> {
        Ok(Self {
            started: bool_field(data, "started")?,
        })
    }
}

/// The `voice_start`, `voice_stop` and `voice_cancel` answer, which share the
/// same `{ ok }` shape: the synchronous checks passed and the action was
/// handed to the worker. The outcome itself arrives through `voice_update`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VoiceOkResult {
    pub ok: bool,
}

impl VoiceOkResult {
    pub(super) fn from_data(data: &Value) -> Result<Self, DesktopRpcError> {
        Ok(Self {
            ok: bool_field(data, "ok")?,
        })
    }
}

/// A finished decode's text, delivered exactly once per recording in a
/// `voice_update` payload. `truncated` marks text the pipeline cut at its
/// length limit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VoiceTranscript {
    pub text: String,
    pub truncated: bool,
}

impl VoiceTranscript {
    fn from_data(data: &Value) -> Result<Self, DesktopRpcError> {
        Ok(Self {
            text: string_field(data, "text")?,
            truncated: bool_field(data, "truncated")?,
        })
    }
}

/// The decoded `voice_update` data: the `voice_status` shape plus the
/// one-shot transcript when a decode finishes and the one-shot live partial
/// while the mic is open (the full recognized text so far, replaced by each
/// event). Emitted on install progress (throttled), recording state changes,
/// partials, transcript delivery and errors; the recording-limit auto-stop
/// delivers its transcript the same way.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VoiceUpdate {
    pub status: VoiceStatus,
    pub transcript: Option<VoiceTranscript>,
    pub partial: Option<String>,
}

impl VoiceUpdate {
    pub(super) fn from_data(data: &Value) -> Result<Self, DesktopRpcError> {
        let transcript = optional_object(data, "transcript")?
            .map(VoiceTranscript::from_data)
            .transpose()?;
        let partial = text_field(data, "partial")?;
        if partial.as_deref() == Some("") {
            return Err(DesktopRpcError::MalformedPayload(
                "partial must be a non-empty string".into(),
            ));
        }
        Ok(Self {
            status: VoiceStatus::from_data(data)?,
            transcript,
            partial,
        })
    }
}

/// An optional nested object field: absent and `null` both decode to `None`,
/// anything else must be an object, matching the other optional helpers.
fn optional_object<'a>(
    data: &'a Value,
    field: &'static str,
) -> Result<Option<&'a Value>, DesktopRpcError> {
    match data.get(field) {
        None | Some(Value::Null) => Ok(None),
        Some(value) if value.is_object() => Ok(Some(value)),
        Some(_) => Err(DesktopRpcError::MalformedPayload(format!(
            "{field} must be an object or null"
        ))),
    }
}
