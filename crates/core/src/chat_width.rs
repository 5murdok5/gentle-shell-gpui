//! Conversation width: how wide an agent tab's conversation and composer
//! get, the person's choice in Configuration › Appearance, saved in the
//! app's `settings.json` ([`SETTINGS_KEY`]) and followed by every tab.

use serde_json::Value;

/// Key of the app's `settings.json`.
pub const SETTINGS_KEY: &str = "chatWidth";

/// The Reading column's width (px at 100 %): the widest a conversation row
/// gets at [`ChatWidth::Reading`].
pub const READING_WIDTH: f32 = 760.;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ChatWidth {
    /// A centered column of a comfortable reading width.
    #[default]
    Reading,
    /// The pane's width, less its margins: side panels opening narrow it,
    /// closing them gives the room back.
    Full,
}

impl ChatWidth {
    pub const ALL: [ChatWidth; 2] = [ChatWidth::Reading, ChatWidth::Full];

    /// What the settings file calls it.
    pub fn id(self) -> &'static str {
        match self {
            ChatWidth::Reading => "reading",
            ChatWidth::Full => "full",
        }
    }

    /// The widest the conversation's column gets (px at 100 %, rem-scaled
    /// by the caller) given its reading width; `None`: the whole pane.
    pub fn cap(self, reading: f32) -> Option<f32> {
        match self {
            ChatWidth::Reading => Some(reading),
            ChatWidth::Full => None,
        }
    }

    /// The saved value; anything unreadable (or from a newer build) is the
    /// default.
    pub fn from_json(value: &Value) -> ChatWidth {
        value
            .as_str()
            .and_then(|text| {
                Self::ALL
                    .into_iter()
                    .find(|width| width.id().eq_ignore_ascii_case(text.trim()))
            })
            .unwrap_or_default()
    }

    pub fn to_json(self) -> Value {
        Value::String(self.id().to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_widths_round_trip_and_unknown_ones_read_as_reading() {
        for width in ChatWidth::ALL {
            assert_eq!(ChatWidth::from_json(&width.to_json()), width);
        }
        assert_eq!(
            ChatWidth::from_json(&Value::from(" Full ")),
            ChatWidth::Full
        );
        assert_eq!(
            ChatWidth::from_json(&Value::from("wide")),
            ChatWidth::Reading
        );
        assert_eq!(ChatWidth::from_json(&Value::Null), ChatWidth::Reading);
    }
}
