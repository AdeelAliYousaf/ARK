const MAX_CHUNK: usize = 170;

/// A streaming Markdown-aware chunker. Sentence boundaries are released as soon
/// as the following space arrives. Long sentences can start at a clause break.
#[derive(Default)]
pub struct Chunker {
    line_start: bool,
    fence: Option<char>,
    probe: Vec<char>,
    pending: String,
    emitted: usize,
}

impl Chunker {
    pub fn new() -> Self {
        Self {
            line_start: true,
            ..Default::default()
        }
    }

    pub fn push(&mut self, delta: &str) -> Vec<String> {
        let mut chunks = Vec::new();
        for ch in delta.chars() {
            if ch == '\n' {
                self.flush_probe(&mut chunks);
                self.line_start = true;
                if self.fence.is_none() {
                    self.append(' ', &mut chunks);
                }
                continue;
            }
            if self.line_start {
                if self.probe.is_empty() && ch.is_whitespace() {
                    continue;
                }
                if matches!(ch, '`' | '~') && self.probe.first().is_none_or(|marker| *marker == ch)
                {
                    self.probe.push(ch);
                    if self.probe.len() == 3 {
                        if self.fence.is_none() {
                            self.fence = Some(ch);
                        } else if self.fence == Some(ch) {
                            self.fence = None;
                        }
                        self.probe.clear();
                        // A fence's language suffix is not speech.
                        self.line_start = false;
                        // Treat the rest of this line as fenced even during a close.
                        self.probe.push('\0');
                    }
                    continue;
                }
                if self.probe.is_empty() && matches!(ch, '#' | '>') {
                    continue;
                }
                self.flush_probe(&mut chunks);
                self.line_start = false;
            }
            if self.fence.is_none() && self.probe.first() != Some(&'\0') {
                self.append(ch, &mut chunks);
            }
        }
        chunks
    }

    pub fn finish(mut self) -> Option<String> {
        if self.fence.is_none() && self.probe.first() != Some(&'\0') {
            for ch in std::mem::take(&mut self.probe) {
                if !matches!(ch, '`' | '\0') {
                    self.pending.push(ch);
                }
            }
        }
        let text = self.pending.trim().to_owned();
        (!text.is_empty()).then_some(text)
    }

    fn flush_probe(&mut self, chunks: &mut Vec<String>) {
        let probe = std::mem::take(&mut self.probe);
        if self.fence.is_none() {
            for marker in probe {
                self.append(marker, chunks);
            }
        }
    }

    fn append(&mut self, ch: char, output: &mut Vec<String>) {
        if matches!(ch, '`' | '*' | '\0') {
            return;
        }
        if ch.is_whitespace() {
            let text = self.pending.trim_end();
            let sentence = sentence_end(text);
            let clause_min = if self.emitted == 0 { 44 } else { 80 };
            let clause = text.len() >= clause_min && tail(text).ends_with([',', ';', ':', '—']);
            if sentence || clause || text.len() >= MAX_CHUNK {
                output.push(text.to_owned());
                self.pending.clear();
                self.emitted += 1;
                return;
            }
            if self.pending.ends_with(' ') || self.pending.is_empty() {
                return;
            }
        }
        self.pending.push(if ch.is_whitespace() { ' ' } else { ch });
    }
}

fn tail(text: &str) -> &str {
    text.trim_end()
        .trim_end_matches(['"', '”', '\'', '’', ')', ']'])
}

pub(super) fn sentence_end(text: &str) -> bool {
    let tail = tail(text);
    match tail.chars().last() {
        Some('?' | '!') => true,
        Some('.') => {
            let word = tail.split_whitespace().next_back().unwrap_or_default();
            let token = word.trim_start_matches(['"', '“', '(', '[']);
            let abbreviations = [
                "mr.", "mrs.", "ms.", "dr.", "prof.", "sr.", "jr.", "st.", "vs.", "e.g.", "i.e.",
                "a.m.", "p.m.", "fig.", "no.", "etc.", "u.s.", "u.k.",
            ];
            !abbreviations
                .iter()
                .any(|abbr| token.eq_ignore_ascii_case(abbr))
                && !(token.len() == 2 && token.as_bytes()[0].is_ascii_alphabetic())
                && !token.ends_with("...")
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn emits_on_a_space_without_a_following_sentence_and_keeps_abbreviations() {
        let mut chunker = Chunker::new();
        assert!(chunker.push("Dr.").is_empty());
        assert!(chunker.push(" Smith measured 2.").is_empty());
        assert!(chunker.push("5 volts.").is_empty());
        assert_eq!(chunker.push(" "), ["Dr. Smith measured 2.5 volts."]);
        assert!(chunker.push("A final fragment").is_empty());
        assert_eq!(chunker.finish().unwrap(), "A final fragment");
    }

    #[test]
    fn handles_split_markdown_fences_and_quoted_punctuation() {
        let mut chunker = Chunker::new();
        assert_eq!(chunker.push("He said “Yes!”\n`"), ["He said “Yes!”"]);
        assert!(chunker.push("``rust\ncode();\n```\n").is_empty());
        assert_eq!(chunker.push("Done. "), ["Done."]);
        assert!(chunker.finish().is_none());
    }

    #[test]
    fn keeps_short_comma_phrases_together() {
        let mut chunker = Chunker::new();
        assert!(chunker.push("Good evening, sir, ").is_empty());
        assert_eq!(
            chunker.push("all systems are online. "),
            ["Good evening, sir, all systems are online."]
        );
    }

    #[test]
    fn starts_at_a_natural_clause_and_reads_all_details() {
        let mut chunker = Chunker::new();
        assert_eq!(
            chunker.push("We can restore your connection safely from here, "),
            ["We can restore your connection safely from here,"]
        );
        assert_eq!(
            chunker.push("one step at a time. Start with Wi-Fi. Here is the detailed procedure. "),
            [
                "one step at a time.",
                "Start with Wi-Fi.",
                "Here is the detailed procedure."
            ]
        );
        assert!(chunker.finish().is_none());
    }
}
