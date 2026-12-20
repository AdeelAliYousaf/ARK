use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize)]
pub struct VisibleControl {
    pub kind: &'static str,
    pub name: String,
    pub x: u16,
    pub y: u16,
    pub focused: bool,
}

pub struct Observation<'a> {
    pub target: &'a str,
    pub image: &'a str,
    pub controls: &'a [VisibleControl],
}

#[derive(Clone, Debug, Serialize)]
pub struct ExecutedAction {
    pub action: Action,
    pub reason: String,
    pub before_control: Option<VisibleControl>,
    pub after_control: Option<VisibleControl>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Key {
    Enter,
    Tab,
    Escape,
    Backspace,
    Delete,
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    PageUp,
    PageDown,
    CtrlA,
    CtrlF,
    CtrlS,
    CtrlZ,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    Click { x: u16, y: u16 },
    DoubleClick { x: u16, y: u16 },
    RightClick { x: u16, y: u16 },
    Scroll { x: u16, y: u16, lines: i8 },
    Type { text: String },
    Press { key: Key },
    Done,
    Blocked,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Decision {
    pub reason: String,
    pub action: Action,
}

impl Action {
    pub fn point(&self) -> Option<(u16, u16)> {
        match *self {
            Self::Click { x, y }
            | Self::DoubleClick { x, y }
            | Self::RightClick { x, y }
            | Self::Scroll { x, y, .. } => Some((x, y)),
            _ => None,
        }
    }

    pub fn validate(&self) -> Result<(), String> {
        if let Some((x, y)) = self.point()
            && (x > 1000 || y > 1000)
        {
            return Err("The model proposed coordinates outside the window.".into());
        }
        match self {
            Self::Scroll { lines, .. } if *lines == 0 || lines.unsigned_abs() > 8 => Err("Scroll must be between one and eight lines.".into()),
            Self::Type { text } if text.is_empty() || text.encode_utf16().count() > 1024 || text.chars().any(char::is_control) => Err("Text must be printable and at most 1024 UTF-16 units. Use explicit key actions for Enter or Tab.".into()),
            _ => Ok(()),
        }
    }

    pub fn terminal(&self) -> bool {
        matches!(self, Self::Done | Self::Blocked)
    }
}

impl Decision {
    pub fn parse(json: &str) -> Result<Self, String> {
        let value: Self = serde_json::from_str(json)
            .map_err(|_| "The vision model returned an invalid action.")?;
        value.action.validate()?;
        if value.reason.trim().is_empty() || value.reason.len() > 1000 {
            return Err("The vision model returned an invalid reason.".into());
        }
        Ok(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_invalid_actions_and_unknown_fields() {
        for json in [
            r#"{"reason":"bad","action":{"kind":"click","x":1001,"y":5}}"#,
            r#"{"reason":"bad","action":{"kind":"type","text":"abc\n"}}"#,
            r#"{"reason":"bad","action":{"kind":"press","key":"win_r"}}"#,
            r#"{"reason":"bad","action":{"kind":"click","x":1,"y":2,"shell":"whoami"}}"#,
            r#"{"reason":"bad","action":{"kind":"scroll","x":1,"y":2,"lines":0}}"#,
        ] {
            assert!(Decision::parse(json).is_err(), "{json}");
        }
        assert!(
            Decision::parse(
                r#"{"reason":"Select visible item","action":{"kind":"click","x":500,"y":200}}"#
            )
            .is_ok()
        );
    }
}
