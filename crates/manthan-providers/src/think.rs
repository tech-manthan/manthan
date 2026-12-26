//! Thinking written into the answer text as `<think>…</think>` (Qwen, DeepSeek R1 and other
//! open-weight models behind a server that does not split it out): the text inside the tags is
//! the model's reasoning, not its answer.
//!
//! [`ThinkSplitter`] takes the answer's text as it streams in and says which part is reasoning
//! and which is answer. Only an opening tag at the very start of the answer (after white space)
//! counts, so an answer that talks *about* `<think>` tags later on is left alone. A tag split
//! across stream chunks is recognised: text that could still turn out to be a tag is held back
//! until it is clear, and given out by [`ThinkSplitter::finish`] at the end.

/// The opening tag.
pub const OPEN: &str = "<think>";
/// The closing tag.
pub const CLOSE: &str = "</think>";

/// One piece of the split text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Piece {
    /// Reasoning (inside the tags).
    Reasoning(String),
    /// Answer text.
    Text(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum State {
    /// Nothing but white space seen yet: an opening tag may still come.
    #[default]
    Start,
    /// Inside `<think>`.
    Inside,
    /// Just after `</think>`: white space before the answer is dropped.
    AfterClose,
    /// Plain answer text from here on.
    Text,
}

/// Splits streamed answer text into reasoning and answer.
#[derive(Debug, Clone, Default)]
pub struct ThinkSplitter {
    state: State,
    /// Text held back: possibly the start of a tag, or white space at the edge of the
    /// reasoning.
    held: String,
    /// Reasoning given out so far (its leading white space is dropped).
    gave_reasoning: bool,
}

impl ThinkSplitter {
    /// A splitter at the start of an answer.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Feeds the next chunk of answer text; returns what can be given out now.
    pub fn push(&mut self, chunk: &str) -> Vec<Piece> {
        let mut out = Vec::new();
        self.held.push_str(chunk);
        loop {
            match self.state {
                State::Start => {
                    let trimmed = self.held.trim_start();
                    if let Some(rest) = trimmed.strip_prefix(OPEN) {
                        self.held = rest.trim_start_matches(['\n', '\r']).to_owned();
                        self.state = State::Inside;
                    } else if OPEN.starts_with(trimmed) {
                        // Empty, or a prefix of the tag: wait for more.
                        return out;
                    } else {
                        self.state = State::Text;
                    }
                }
                State::Inside => {
                    if !self.gave_reasoning {
                        self.held = self.held.trim_start().to_owned();
                    }
                    if let Some(at) = self.held.find(CLOSE) {
                        let reasoning = self.held[..at].trim_end().to_owned();
                        if !reasoning.is_empty() {
                            out.push(Piece::Reasoning(reasoning));
                        }
                        self.held = self.held[at + CLOSE.len()..].to_owned();
                        self.state = State::AfterClose;
                    } else {
                        // Keep back what could be the start of the closing tag, and the white
                        // space before it (the end of the reasoning is trimmed).
                        let keep = partial_suffix(&self.held, CLOSE);
                        let body = &self.held[..self.held.len() - keep];
                        let give = body.trim_end().len();
                        if give > 0 {
                            self.gave_reasoning = true;
                            out.push(Piece::Reasoning(self.held[..give].to_owned()));
                            self.held = self.held[give..].to_owned();
                        }
                        return out;
                    }
                }
                State::AfterClose => {
                    let trimmed = self.held.trim_start();
                    if trimmed.is_empty() {
                        self.held.clear();
                        return out;
                    }
                    self.held = trimmed.to_owned();
                    self.state = State::Text;
                }
                State::Text => {
                    if !self.held.is_empty() {
                        out.push(Piece::Text(std::mem::take(&mut self.held)));
                    }
                    return out;
                }
            }
        }
    }

    /// The end of the answer: gives out what was held back (an unclosed `<think>` is all
    /// reasoning; text that only looked like the start of a tag is answer text).
    pub fn finish(&mut self) -> Vec<Piece> {
        let held = std::mem::take(&mut self.held);
        let piece = match self.state {
            State::Inside => Piece::Reasoning(if self.gave_reasoning {
                held.trim_end().to_owned()
            } else {
                held.trim().to_owned()
            }),
            State::Start | State::Text => Piece::Text(held),
            State::AfterClose => return Vec::new(),
        };
        let empty = matches!(&piece, Piece::Reasoning(t) | Piece::Text(t) if t.trim().is_empty());
        if empty { Vec::new() } else { vec![piece] }
    }
}

/// The length of the longest end of `text` that is a proper start of `tag`.
fn partial_suffix(text: &str, tag: &str) -> usize {
    (1..tag.len())
        .rev()
        .find(|&n| {
            text.len() >= n && text.is_char_boundary(text.len() - n) && text.ends_with(&tag[..n])
        })
        .unwrap_or(0)
}

/// Splits a whole answer (a finished text, such as one in a saved session): the reasoning, if
/// the text starts with `<think>` or has a `</think>` with no opening tag before it (servers
/// whose chat template opens the tag in the prompt), and the answer.
#[must_use]
pub fn split_text(text: &str) -> (Option<String>, String) {
    let trimmed = text.trim_start();
    if trimmed.starts_with(OPEN) {
        let mut splitter = ThinkSplitter::new();
        let mut pieces = splitter.push(text);
        pieces.extend(splitter.finish());
        let mut reasoning = String::new();
        let mut answer = String::new();
        for piece in pieces {
            match piece {
                Piece::Reasoning(t) => reasoning.push_str(&t),
                Piece::Text(t) => answer.push_str(&t),
            }
        }
        let reasoning = reasoning.trim().to_owned();
        return ((!reasoning.is_empty()).then_some(reasoning), answer);
    }
    if let Some(at) = text.find(CLOSE)
        && !text[..at].contains(OPEN)
    {
        let reasoning = text[..at].trim().to_owned();
        let answer = text[at + CLOSE.len()..].trim_start().to_owned();
        return ((!reasoning.is_empty()).then_some(reasoning), answer);
    }
    (None, text.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(chunks: &[&str]) -> (String, String) {
        let mut s = ThinkSplitter::new();
        let mut pieces = Vec::new();
        for c in chunks {
            pieces.extend(s.push(c));
        }
        pieces.extend(s.finish());
        let mut reasoning = String::new();
        let mut text = String::new();
        for p in pieces {
            match p {
                Piece::Reasoning(t) => reasoning.push_str(&t),
                Piece::Text(t) => text.push_str(&t),
            }
        }
        (reasoning, text)
    }

    #[test]
    fn splits_a_think_block_at_the_start() {
        assert_eq!(
            run(&["<think>\nweigh it\n</think>\n\nThe answer."]),
            ("weigh it".into(), "The answer.".into())
        );
    }

    #[test]
    fn tags_split_across_chunks_are_found() {
        let text = "<think>\nI should mention <b>tags</b>.\n</think>\n\nHi there!";
        for size in 1..=9 {
            let chunks: Vec<String> = text
                .chars()
                .collect::<Vec<_>>()
                .chunks(size)
                .map(|c| c.iter().collect())
                .collect();
            let refs: Vec<&str> = chunks.iter().map(String::as_str).collect();
            assert_eq!(
                run(&refs),
                ("I should mention <b>tags</b>.".into(), "Hi there!".into()),
                "chunk size {size}"
            );
        }
    }

    #[test]
    fn text_without_tags_passes_through() {
        assert_eq!(
            run(&["Hello ", "world"]),
            (String::new(), "Hello world".into())
        );
        assert_eq!(
            run(&["<", "b>bold</b>"]),
            (String::new(), "<b>bold</b>".into())
        );
        assert_eq!(
            run(&["  <thi", "s is not a tag"]),
            (String::new(), "  <this is not a tag".into())
        );
        // A tag later in the answer is the answer's own text.
        assert_eq!(
            run(&["Use <think> tags like <think>this</think>."]),
            (
                String::new(),
                "Use <think> tags like <think>this</think>.".into()
            )
        );
        // Only a prefix of the tag, then the end.
        assert_eq!(run(&["<thi"]), (String::new(), "<thi".into()));
    }

    #[test]
    fn unclosed_thinking_is_all_reasoning() {
        assert_eq!(
            run(&["<think>\nstill thinking when the limit hit"]),
            ("still thinking when the limit hit".into(), String::new())
        );
    }

    #[test]
    fn reasoning_streams_before_the_close() {
        let mut s = ThinkSplitter::new();
        // White space at the edge is held back until more text comes.
        assert_eq!(
            s.push("<think>first "),
            vec![Piece::Reasoning("first".into())]
        );
        // `</th` might be the closing tag: held back.
        assert_eq!(s.push("part</th"), vec![Piece::Reasoning(" part".into())]);
        assert_eq!(s.push("ink>"), Vec::<Piece>::new());
        assert_eq!(s.push("\n\nanswer"), vec![Piece::Text("answer".into())]);
        assert_eq!(s.finish(), Vec::<Piece>::new());
    }

    #[test]
    fn multibyte_text_near_a_partial_tag() {
        assert_eq!(
            run(&["<think>日本語</", "think>答え"]),
            ("日本語".into(), "答え".into())
        );
    }

    #[test]
    fn whole_texts_split() {
        assert_eq!(
            split_text("<think>a\nb</think>\n\nanswer"),
            (Some("a\nb".into()), "answer".into())
        );
        assert_eq!(
            split_text("reasoning only closed\n</think>\nanswer"),
            (Some("reasoning only closed".into()), "answer".into())
        );
        assert_eq!(split_text("plain"), (None, "plain".into()));
        assert_eq!(
            split_text("say <think> then </think>"),
            (None, "say <think> then </think>".into())
        );
        assert_eq!(
            split_text("<think>open"),
            (Some("open".into()), String::new())
        );
    }
}
