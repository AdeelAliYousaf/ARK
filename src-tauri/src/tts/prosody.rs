#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Tone {
    #[default]
    Neutral,
    Happy,
    Concerned,
    Serious,
    Reassuring,
    Humorous,
    Urgent,
}

#[derive(Clone, Copy)]
pub(super) struct Delivery {
    pub speed: f32,
    pub pause_ms: usize,
}

impl Tone {
    fn parse(cue: &str) -> Self {
        match cue {
            "happy" => Self::Happy,
            "concerned" => Self::Concerned,
            "serious" => Self::Serious,
            "reassuring" => Self::Reassuring,
            "humorous" => Self::Humorous,
            "urgent" => Self::Urgent,
            _ => Self::Neutral,
        }
    }

    pub(super) fn delivery(self, speed: f32, text: &str) -> Delivery {
        let (pace, clause, sentence) = match self {
            Self::Neutral => (1.00, 40, 80),
            Self::Happy => (1.05, 30, 65),
            Self::Concerned => (0.96, 45, 95),
            Self::Serious => (0.97, 45, 90),
            Self::Reassuring => (0.94, 50, 100),
            Self::Humorous => (1.03, 45, 85),
            Self::Urgent => (1.08, 25, 55),
        };
        let is_sentence = super::chunker::sentence_end(text);
        Delivery {
            speed: (speed * pace).clamp(0.7, 1.2),
            pause_ms: if is_sentence { sentence } else { clause },
        }
    }
}

/// Removes one optional delivery cue at the start of the model's reply.
/// Ordinary text passes as soon as it can no longer be a cue.
#[derive(Default)]
pub(super) struct ReplyCue {
    pending: String,
    decided: bool,
    pub tone: Tone,
}

impl ReplyCue {
    pub fn push(&mut self, text: String) -> Option<String> {
        const PREFIX: &str = "[[tone=";
        const MAX_CUE_BYTES: usize = 32;
        if self.decided {
            return Some(text);
        }
        self.pending.push_str(&text);
        let head = self.pending.trim_start();
        if let Some(cue) = head.strip_prefix(PREFIX) {
            if let Some((label, rest)) = cue.split_once("]]")
                && self.pending.len() - rest.len() <= MAX_CUE_BYTES
            {
                self.tone = Tone::parse(label);
                self.decided = true;
                let text = rest.trim_start().to_owned();
                self.pending.clear();
                return (!text.is_empty()).then_some(text);
            }
            if cue.len() + PREFIX.len() < MAX_CUE_BYTES
                && cue
                    .strip_suffix(']')
                    .unwrap_or(cue)
                    .bytes()
                    .all(|byte| byte.is_ascii_lowercase())
            {
                return None;
            }
        } else if PREFIX.starts_with(head) && self.pending.len() < MAX_CUE_BYTES {
            return None;
        }
        self.decided = true;
        self.finish()
    }

    pub fn finish(&mut self) -> Option<String> {
        let text = std::mem::take(&mut self.pending);
        (!text.is_empty()).then_some(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_split_cue_and_passes_ordinary_text_without_waiting() {
        let mut cue = ReplyCue::default();
        assert!(cue.push("[[tone=re".into()).is_none());
        assert!(cue.push("assuring]".into()).is_none());
        assert_eq!(
            cue.push("] Take your time.".into()).unwrap(),
            "Take your time."
        );
        assert_eq!(cue.tone, Tone::Reassuring);
        assert_eq!(cue.push(" Next.".into()).unwrap(), " Next.");
        let mut plain = ReplyCue::default();
        assert_eq!(plain.push("Here".into()).unwrap(), "Here");
        assert_eq!(plain.tone, Tone::Neutral);
    }

    #[test]
    fn pacing_stays_within_supported_speed_and_pause_ranges() {
        let urgent = Tone::Urgent.delivery(1.2, "Take this step now.");
        let reassuring = Tone::Reassuring.delivery(1.0, "One step at a time.");
        assert_eq!(urgent.speed, 1.2);
        assert!(reassuring.speed < 1.0);
        assert!(urgent.pause_ms < reassuring.pause_ms);
    }
}
