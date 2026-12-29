//! Questions the agent asks the user (`input_requested`): from the model's `ask_user` tool or
//! an MCP server's elicitation request. A question with choices shows them as a list (Up/Down
//! and Enter, or the number); one without choices takes a typed answer; an MCP question with a
//! form schema asks each field in turn. Esc declines. The answer goes back as
//! `Op::ProvideInput`.

use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use manthan_agent_protocol::{InputRequest, InputRequestId, InputResponse, InputSource};
use serde_json::{Map, Value};

/// One field of an MCP form (a property of the requested schema).
#[derive(Debug, Clone, PartialEq)]
pub struct Field {
    /// Property name.
    pub name: String,
    /// What the server says about it (`title`, else `description`).
    pub about: Option<String>,
    /// `string`, `number`, `integer` or `boolean`.
    pub kind: FieldKind,
    /// Must be answered.
    pub required: bool,
    /// Allowed values (`enum`, or true/false for a boolean).
    pub choices: Vec<String>,
}

/// The JSON type of a form field.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FieldKind {
    /// Text.
    String,
    /// A number.
    Number,
    /// A whole number.
    Integer,
    /// Yes or no.
    Boolean,
}

/// An open question.
#[derive(Debug, Clone, PartialEq)]
pub struct Question {
    /// The request.
    pub request: InputRequest,
    /// The form fields (empty: one answer, the whole reply).
    pub fields: Vec<Field>,
    /// Which field is being asked.
    pub field: usize,
    /// Answers given so far, by field name.
    pub answers: Map<String, Value>,
    /// The highlighted choice; `choices().len()` is the "type an answer" row.
    pub selected: usize,
    /// The typed answer.
    pub text: String,
    /// Typing a free answer to a question that has choices.
    pub typing: bool,
    /// A problem with the last answer, or a reminder of the keys.
    pub hint: Option<String>,
    /// When it opened, or when the last key that came too soon after that was ignored.
    pub quiet_since: Instant,
}

/// What a key did to the question.
#[derive(Debug, Clone, PartialEq)]
pub enum Outcome {
    /// Still open.
    Open,
    /// Answered (or declined): send this.
    Done(InputRequestId, InputResponse),
}

/// What the question box says when a key came while the user was still typing.
pub const EARLY_KEY_HINT: &str =
    "this question just opened: keys typed right away are ignored; press your answer again";

impl Question {
    /// A question for `request`.
    pub fn new(request: InputRequest) -> Self {
        let fields = request.schema.as_ref().map(form_fields).unwrap_or_default();
        Self {
            request,
            fields,
            field: 0,
            answers: Map::new(),
            selected: 0,
            text: String::new(),
            typing: false,
            hint: None,
            quiet_since: Instant::now(),
        }
    }

    /// Who asks, for the box's title.
    pub fn asker(&self) -> String {
        match &self.request.source {
            InputSource::McpElicitation { server } => format!("MCP server {server} asks"),
            _ => "The agent asks".to_owned(),
        }
    }

    /// The field being asked, for a form.
    pub fn current_field(&self) -> Option<&Field> {
        self.fields.get(self.field)
    }

    /// The choices offered now: the request's options, or the current field's.
    pub fn choices(&self) -> Vec<String> {
        match self.current_field() {
            Some(f) => f.choices.clone(),
            None => self.request.options.clone(),
        }
    }

    /// Whether a free answer may be typed besides the choices (not for a field whose values
    /// are fixed).
    pub fn may_type(&self) -> bool {
        self.current_field().is_none_or(|f| f.choices.is_empty())
    }

    /// Whether the answer is typed now (no choices, or the "type an answer" row was taken).
    pub fn is_typing(&self) -> bool {
        self.typing || self.choices().is_empty()
    }

    /// Reacts to a key. `delay`: keys that answer count only once the keyboard was quiet
    /// this long since the question opened.
    pub fn key(&mut self, key: KeyEvent, delay: Duration) -> Outcome {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let answers = matches!(key.code, KeyCode::Enter | KeyCode::Esc)
            || (matches!(key.code, KeyCode::Char(c) if c.is_ascii_digit()) && !self.is_typing());
        if answers && !ctrl && self.quiet_since.elapsed() < delay {
            self.quiet_since = Instant::now();
            self.hint = Some(EARLY_KEY_HINT.into());
            return Outcome::Open;
        }
        self.hint = None;
        match key.code {
            KeyCode::Char('c') if ctrl => return self.finish(InputResponse::Cancel),
            KeyCode::Esc if self.typing && !self.choices().is_empty() => self.typing = false,
            KeyCode::Esc => return self.finish(InputResponse::Decline),
            KeyCode::Enter if key.modifiers.contains(KeyModifiers::ALT) && self.is_typing() => {
                self.text.push('\n');
            }
            KeyCode::Enter => return self.enter(),
            _ if self.is_typing() => self.edit(key),
            KeyCode::Up => self.selected = self.selected.saturating_sub(1),
            KeyCode::Down => {
                let last = self.choices().len() - usize::from(!self.may_type());
                self.selected = (self.selected + 1).min(last);
            }
            KeyCode::Char(c) if c.is_ascii_digit() => {
                let n = c
                    .to_digit(10)
                    .and_then(|d| usize::try_from(d).ok())
                    .unwrap_or(0);
                if n >= 1 && n <= self.choices().len() {
                    self.selected = n - 1;
                    return self.enter();
                }
            }
            KeyCode::Char(c) if !ctrl && self.may_type() => {
                // Typing on the list starts a free answer.
                self.typing = true;
                self.text.push(c);
            }
            _ => {}
        }
        Outcome::Open
    }

    /// Pasted text goes into the typed answer.
    pub fn paste(&mut self, text: &str) {
        if self.may_type() {
            self.typing = !self.choices().is_empty() || self.typing;
            self.text.push_str(text);
        }
    }

    fn edit(&mut self, key: KeyEvent) {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Backspace => {
                self.text.pop();
            }
            KeyCode::Char('u') if ctrl => self.text.clear(),
            KeyCode::Char(c) if !ctrl => self.text.push(c),
            _ => {}
        }
    }

    /// Enter: take the highlighted choice or the typed text.
    fn enter(&mut self) -> Outcome {
        let choices = self.choices();
        let answer = if self.is_typing() {
            self.text.trim().to_owned()
        } else if let Some(choice) = choices.get(self.selected) {
            choice.clone()
        } else {
            // The "type an answer" row.
            self.typing = true;
            return Outcome::Open;
        };
        let Some(field) = self.current_field().cloned() else {
            if answer.is_empty() {
                self.hint = Some("type an answer, or Esc to decline".into());
                return Outcome::Open;
            }
            return self.finish(InputResponse::Accept {
                content: Value::String(answer),
            });
        };
        if answer.is_empty() && field.required {
            self.hint = Some(format!("{} is required (Esc declines)", field.name));
            return Outcome::Open;
        }
        if !answer.is_empty() {
            match field_value(&field, &answer) {
                Ok(v) => {
                    self.answers.insert(field.name.clone(), v);
                }
                Err(e) => {
                    self.hint = Some(e);
                    return Outcome::Open;
                }
            }
        }
        self.field += 1;
        self.selected = 0;
        self.text.clear();
        self.typing = false;
        if self.field < self.fields.len() {
            return Outcome::Open;
        }
        let content = Value::Object(std::mem::take(&mut self.answers));
        self.finish(InputResponse::Accept { content })
    }

    fn finish(&self, response: InputResponse) -> Outcome {
        Outcome::Done(self.request.id, response)
    }
}

/// The fields of an elicitation schema: a flat object of primitive properties, in the order
/// the server wrote them. A schema without properties has no fields (the answer is one text).
pub fn form_fields(schema: &Value) -> Vec<Field> {
    let required: Vec<&str> = schema
        .get("required")
        .and_then(Value::as_array)
        .map(|r| r.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    let Some(props) = schema.get("properties").and_then(Value::as_object) else {
        return Vec::new();
    };
    // Required fields first, in the order `required` names them; then the rest by name (JSON
    // objects carry no order here).
    let mut names: Vec<&String> = props.keys().collect();
    names.sort_by_key(|n| {
        (
            required.iter().position(|r| r == n).unwrap_or(usize::MAX),
            (*n).clone(),
        )
    });
    names
        .into_iter()
        .filter_map(|name| props.get(name).map(|p| (name, p)))
        .map(|(name, p)| {
            let kind = match p.get("type").and_then(Value::as_str) {
                Some("number") => FieldKind::Number,
                Some("integer") => FieldKind::Integer,
                Some("boolean") => FieldKind::Boolean,
                _ => FieldKind::String,
            };
            let mut choices: Vec<String> = p
                .get("enum")
                .and_then(Value::as_array)
                .map(|e| {
                    e.iter()
                        .map(|v| v.as_str().map_or_else(|| v.to_string(), str::to_owned))
                        .collect()
                })
                .unwrap_or_default();
            if kind == FieldKind::Boolean && choices.is_empty() {
                choices = vec!["yes".into(), "no".into()];
            }
            let about = ["title", "description"]
                .iter()
                .find_map(|k| p.get(*k).and_then(Value::as_str))
                .map(str::to_owned);
            Field {
                name: name.clone(),
                about,
                kind,
                required: required.contains(&name.as_str()),
                choices,
            }
        })
        .collect()
}

/// `answer` as the JSON value `field` takes.
fn field_value(field: &Field, answer: &str) -> Result<Value, String> {
    match field.kind {
        FieldKind::String => Ok(Value::String(answer.to_owned())),
        FieldKind::Boolean => match answer.to_ascii_lowercase().as_str() {
            "yes" | "y" | "true" => Ok(Value::Bool(true)),
            "no" | "n" | "false" => Ok(Value::Bool(false)),
            _ => Err(format!("{}: answer yes or no", field.name)),
        },
        FieldKind::Integer => answer
            .parse::<i64>()
            .map(Value::from)
            .map_err(|_| format!("{}: a whole number, not {answer}", field.name)),
        FieldKind::Number => answer
            .parse::<f64>()
            .ok()
            .and_then(serde_json::Number::from_f64)
            .map(Value::Number)
            .ok_or_else(|| format!("{}: a number, not {answer}", field.name)),
    }
}

/// The text of a question box (unstyled lines and which of them is the cursor row), for the
/// renderer.
pub fn lines(q: &Question) -> Vec<(LineKind, String)> {
    let mut out: Vec<(LineKind, String)> = q
        .request
        .message
        .lines()
        .map(|l| (LineKind::Message, l.to_owned()))
        .collect();
    if let Some(field) = q.current_field() {
        let mut label = format!(
            "{} ({} of {}){}",
            field.name,
            q.field + 1,
            q.fields.len(),
            if field.required { ", required" } else { "" }
        );
        if let Some(about) = &field.about {
            label.push_str(": ");
            label.push_str(about);
        }
        out.push((LineKind::Field, label));
    }
    let choices = q.choices();
    for (i, c) in choices.iter().enumerate() {
        let selected = !q.is_typing() && q.selected == i;
        out.push((
            if selected {
                LineKind::Selected
            } else {
                LineKind::Choice
            },
            format!("{}{}. {c}", if selected { "› " } else { "  " }, i + 1),
        ));
    }
    if !choices.is_empty() && q.may_type() {
        let selected = !q.is_typing() && q.selected == choices.len();
        out.push((
            if selected {
                LineKind::Selected
            } else {
                LineKind::Choice
            },
            format!(
                "{}{}. type an answer",
                if selected { "› " } else { "  " },
                choices.len() + 1
            ),
        ));
    }
    if q.is_typing() {
        out.push((LineKind::Input, format!("answer: {}", q.text)));
    }
    let keys = if q.is_typing() {
        if choices.is_empty() {
            "Enter send · Esc decline"
        } else {
            "Enter send · Esc back to the choices"
        }
    } else {
        "↑↓ choose · Enter or 1-9 pick · Esc decline"
    };
    out.push((LineKind::Keys, keys.to_owned()));
    if let Some(hint) = &q.hint {
        out.push((LineKind::Hint, hint.clone()));
    }
    out
}

/// What a line of the question box is, for its style.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineKind {
    /// The question.
    Message,
    /// The form field asked.
    Field,
    /// A choice.
    Choice,
    /// The highlighted choice.
    Selected,
    /// The typed answer.
    Input,
    /// The keys.
    Keys,
    /// A problem or reminder.
    Hint,
}

#[cfg(test)]
mod tests {
    use manthan_agent_protocol::{ToolCallId, TurnId};
    use serde_json::json;

    use super::*;

    fn request(options: &[&str], schema: Option<Value>) -> InputRequest {
        InputRequest {
            id: InputRequestId::new_v7(),
            turn_id: TurnId::new_v7(),
            source: InputSource::AskUser {
                call_id: ToolCallId("call_1".into()),
            },
            message: "Which database?".into(),
            options: options.iter().map(|s| (*s).to_owned()).collect(),
            schema,
        }
    }

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn typed(q: &mut Question, text: &str) {
        for c in text.chars() {
            assert_eq!(q.key(key(KeyCode::Char(c)), Duration::ZERO), Outcome::Open);
        }
    }

    fn accepted(outcome: Outcome) -> Value {
        match outcome {
            Outcome::Done(_, InputResponse::Accept { content }) => content,
            other => panic!("not accepted: {other:?}"),
        }
    }

    #[test]
    fn choices_pick_by_arrow_and_number() {
        let mut q = Question::new(request(&["sqlite", "postgres"], None));
        assert_eq!(q.key(key(KeyCode::Down), Duration::ZERO), Outcome::Open);
        assert_eq!(
            accepted(q.key(key(KeyCode::Enter), Duration::ZERO)),
            json!("postgres")
        );
        let mut q = Question::new(request(&["sqlite", "postgres"], None));
        assert_eq!(
            accepted(q.key(key(KeyCode::Char('1')), Duration::ZERO)),
            json!("sqlite")
        );
        // A number past the list does nothing.
        let mut q = Question::new(request(&["a"], None));
        assert_eq!(
            q.key(key(KeyCode::Char('7')), Duration::ZERO),
            Outcome::Open
        );
    }

    #[test]
    fn a_free_answer_besides_the_choices() {
        let mut q = Question::new(request(&["sqlite"], None));
        q.key(key(KeyCode::Down), Duration::ZERO);
        // The "type an answer" row switches to typing.
        assert_eq!(q.key(key(KeyCode::Enter), Duration::ZERO), Outcome::Open);
        assert!(q.is_typing());
        typed(&mut q, "duckdb");
        assert_eq!(
            accepted(q.key(key(KeyCode::Enter), Duration::ZERO)),
            json!("duckdb")
        );
        // Typing on the list also starts an answer; Esc goes back to the list first.
        let mut q = Question::new(request(&["sqlite"], None));
        typed(&mut q, "x");
        assert!(q.typing);
        assert_eq!(q.key(key(KeyCode::Esc), Duration::ZERO), Outcome::Open);
        assert!(!q.typing);
        assert!(matches!(
            q.key(key(KeyCode::Esc), Duration::ZERO),
            Outcome::Done(_, InputResponse::Decline)
        ));
    }

    #[test]
    fn free_text_needs_something() {
        let mut q = Question::new(request(&[], None));
        assert_eq!(q.key(key(KeyCode::Enter), Duration::ZERO), Outcome::Open);
        assert!(q.hint.as_deref().unwrap().contains("type an answer"));
        typed(&mut q, "use  ");
        q.key(key(KeyCode::Backspace), Duration::ZERO);
        typed(&mut q, "it");
        assert_eq!(
            accepted(q.key(key(KeyCode::Enter), Duration::ZERO)),
            json!("use it")
        );
        let mut q = Question::new(request(&[], None));
        q.paste("pasted");
        assert_eq!(
            accepted(q.key(key(KeyCode::Enter), Duration::ZERO)),
            json!("pasted")
        );
        let mut q = Question::new(request(&[], None));
        assert!(matches!(
            q.key(
                KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL),
                Duration::ZERO
            ),
            Outcome::Done(_, InputResponse::Cancel)
        ));
    }

    #[test]
    fn keys_right_after_it_opens_are_ignored() {
        let mut q = Question::new(request(&["a"], None));
        assert_eq!(
            q.key(key(KeyCode::Enter), Duration::from_secs(60)),
            Outcome::Open
        );
        assert_eq!(q.hint.as_deref(), Some(EARLY_KEY_HINT));
        assert_eq!(
            q.key(key(KeyCode::Esc), Duration::from_secs(60)),
            Outcome::Open
        );
        // Arrows are not answers and are taken at once.
        assert_eq!(
            q.key(key(KeyCode::Down), Duration::from_secs(60)),
            Outcome::Open
        );
        assert_eq!(q.selected, 1);
    }

    #[test]
    fn a_form_asks_each_field() {
        let schema = json!({
            "type": "object",
            "properties": {
                "name": {"type": "string", "title": "Your name"},
                "age": {"type": "integer"},
                "ratio": {"type": "number"},
                "ok": {"type": "boolean"},
                "colour": {"type": "string", "enum": ["red", "blue"]}
            },
            "required": ["name", "colour"]
        });
        let mut q = Question::new(request(&[], Some(schema)));
        let names: Vec<&str> = q.fields.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(
            names,
            ["name", "colour", "age", "ok", "ratio"],
            "required first"
        );
        assert_eq!(q.fields[3].choices, ["yes", "no"]);
        // A required field cannot be left empty.
        assert_eq!(q.key(key(KeyCode::Enter), Duration::ZERO), Outcome::Open);
        assert!(q.hint.as_deref().unwrap().contains("required"));
        typed(&mut q, "Ada");
        q.key(key(KeyCode::Enter), Duration::ZERO);
        assert_eq!(q.current_field().unwrap().name, "colour");
        // A field with fixed values cannot be typed.
        assert!(!q.may_type());
        typed(&mut q, "z");
        assert!(!q.typing);
        q.key(key(KeyCode::Down), Duration::ZERO);
        q.key(key(KeyCode::Down), Duration::ZERO);
        assert_eq!(q.selected, 1, "no type-an-answer row");
        q.key(key(KeyCode::Enter), Duration::ZERO);
        typed(&mut q, "x");
        q.key(key(KeyCode::Enter), Duration::ZERO);
        assert!(q.hint.as_deref().unwrap().contains("whole number"));
        q.key(key(KeyCode::Backspace), Duration::ZERO);
        typed(&mut q, "36");
        q.key(key(KeyCode::Enter), Duration::ZERO);
        assert_eq!(q.current_field().unwrap().name, "ok");
        q.key(key(KeyCode::Char('1')), Duration::ZERO);
        // An optional field may be skipped.
        assert_eq!(q.current_field().unwrap().name, "ratio");
        let content = accepted(q.key(key(KeyCode::Enter), Duration::ZERO));
        assert_eq!(
            content,
            json!({"name": "Ada", "age": 36, "ok": true, "colour": "blue"})
        );
    }

    #[test]
    fn the_box_lists_choices_and_keys() {
        let q = Question::new(request(&["sqlite", "postgres"], None));
        let text: Vec<String> = lines(&q).into_iter().map(|(_, t)| t).collect();
        assert_eq!(
            text,
            [
                "Which database?",
                "› 1. sqlite",
                "  2. postgres",
                "  3. type an answer",
                "↑↓ choose · Enter or 1-9 pick · Esc decline"
            ]
        );
        let mut mcp = request(
            &[],
            Some(json!({"properties": {"colour": {"type": "string"}}})),
        );
        mcp.source = InputSource::McpElicitation {
            server: "paint".into(),
        };
        let q = Question::new(mcp);
        assert_eq!(q.asker(), "MCP server paint asks");
        let text: Vec<String> = lines(&q).into_iter().map(|(_, t)| t).collect();
        assert_eq!(text[1], "colour (1 of 1)");
        assert_eq!(text[2], "answer: ");
    }
}
