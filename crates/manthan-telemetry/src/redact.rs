//! Removes secrets and prompt text from everything that is logged, exported or audited
//! (ADR-0016, T-PRIV-01).
//!
//! Two rules work together. A field whose **name** is sensitive loses its whole value. Every other
//! string is **scanned**: for tokens that are recognisable by themselves (`mk_live_…`, `mki_…`,
//! JWTs, long random strings, password hashes, PEM keys), for `name: value` pairs with a sensitive
//! name in any common notation (JSON, `Debug`, headers, query strings), and for URL queries and
//! credentials.
//!
//! When in doubt it removes too much. What it cannot find is a secret without a recognisable shape
//! or name, such as a bare password in a sentence: wrap those in `Secret` and never format them.

use std::borrow::Cow;

use serde_json::Value;

/// What stands in for a removed value.
pub(crate) const REDACTED: &str = "<redacted>";

/// Whether prompt and completion text may pass.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Prompts {
    Remove,
    /// Only for the events of [`crate::log_prompt`]. Secrets are still removed.
    Keep,
}

/// A sensitive name, by how far its value reaches when it is not quoted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    /// One word.
    Token,
    /// The rest of the line: header values contain spaces.
    Header,
    /// The rest of the text: pass phrases contain anything.
    Password,
    /// The rest of the text.
    Prompt,
}

const PASSWORD_PARTS: [&str; 3] = ["password", "passwd", "passphrase"];
const HEADER_PARTS: [&str; 2] = ["cookie", "authorization"];
const TOKEN_PARTS: [&str; 6] = [
    "secret",
    "apikey",
    "csrf",
    "credential",
    "privatekey",
    "bearer",
];
const TOKEN_NAMES: [&str; 12] = [
    "invite",
    "invitecode",
    "inviteurl",
    "devicecode",
    "usercode",
    "otp",
    "signingkey",
    "keyhash",
    "tokenhash",
    "codehash",
    "query",
    "querystring",
];
const PROMPT_NAMES: [&str; 22] = [
    "prompt",
    "prompts",
    "systemprompt",
    "completion",
    "completions",
    "content",
    "messages",
    "input",
    "inputs",
    "output",
    "text",
    "body",
    "requestbody",
    "responsebody",
    "arguments",
    "reasoning",
    "reasoningcontent",
    "refusal",
    "delta",
    "choices",
    "instructions",
    "embedding",
];
/// `api_key_id`, `token_count`, `secret_file`, `password_changed_at`: about a secret, not one.
const HARMLESS_ENDS: [&str; 14] = [
    "id", "ids", "count", "enabled", "ttl", "env", "file", "len", "kind", "type", "policy",
    "expiry", "at", "prefix",
];

/// Sorts a field, JSON key, header or parameter name. Only its last dotted segment counts.
fn classify(name: &str, prompts: Prompts) -> Option<Kind> {
    let name = name.trim_end_matches('.');
    let last = name.rsplit('.').next().unwrap_or(name);
    // `refresh_token`, `refresh-token` and `refreshToken` are the same name.
    let name: String = last
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .collect();
    let has = |parts: &[&str]| parts.iter().any(|p| name.contains(p));
    if PROMPT_NAMES.contains(&name.as_str()) {
        return (prompts == Prompts::Remove).then_some(Kind::Prompt);
    }
    if HARMLESS_ENDS.iter().any(|end| name.ends_with(end)) {
        None
    } else if has(&PASSWORD_PARTS) || name == "pwd" {
        Some(Kind::Password)
    } else if has(&HEADER_PARTS) {
        Some(Kind::Header)
    } else if has(&TOKEN_PARTS)
        || name.ends_with("token")
        || name.ends_with("jwt")
        || TOKEN_NAMES.contains(&name.as_str())
    {
        Some(Kind::Token)
    } else {
        None
    }
}

/// Cleans the value of a named field.
pub(crate) fn field(name: &str, value: Value, prompts: Prompts) -> Value {
    match (classify(name, prompts), value) {
        (_, value @ (Value::Null | Value::Bool(_)))
        | (Some(Kind::Prompt) | None, value @ Value::Number(_)) => value,
        (Some(_), _) => Value::String(REDACTED.to_owned()),
        (None, Value::String(text)) => Value::String(match scrub(&text, prompts) {
            Cow::Borrowed(_) => text,
            Cow::Owned(clean) => clean,
        }),
        (None, Value::Array(items)) => items
            .into_iter()
            .map(|item| field("", item, prompts))
            .collect(),
        (None, Value::Object(map)) => Value::Object(
            map.into_iter()
                .map(|(key, item)| {
                    let item = field(&key, item, prompts);
                    (scrub(&key, prompts).into_owned(), item)
                })
                .collect(),
        ),
    }
}

/// Whether the whole value of a field with this name must go.
pub(crate) fn is_sensitive(name: &str) -> bool {
    classify(name, Prompts::Remove).is_some()
}

/// Cleans free text.
pub(crate) fn scrub(text: &str, prompts: Prompts) -> Cow<'_, str> {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    // Inside a word that has a `/`, so a `?` or `#` starts a query or fragment.
    let mut in_path = false;
    while i < bytes.len() {
        let rest = &text[i..];
        if is_word(bytes[i]) {
            i = word(text, i, prompts, &mut out);
            continue;
        }
        if rest.starts_with("$argon2") {
            out.push_str(REDACTED);
            i += rest.find(ends_word).unwrap_or(rest.len());
            continue;
        }
        if let Some(authority) = rest.strip_prefix("://") {
            out.push_str("://");
            i += 3;
            in_path = true;
            let end = authority
                .find(|c: char| ends_word(c) || matches!(c, '/' | '?' | '#'))
                .unwrap_or(authority.len());
            if let Some(at) = authority[..end].rfind('@') {
                out.push_str(REDACTED);
                i += at;
            }
            continue;
        }
        if in_path && matches!(bytes[i], b'?' | b'#') {
            let end = rest[1..].find(ends_word).map_or(rest.len(), |n| n + 1);
            if end > 1 && (bytes[i] == b'?' || rest[..end].contains('=')) {
                out.push(char::from(bytes[i]));
                out.push_str(REDACTED);
                i += end;
                continue;
            }
        }
        let c = rest.chars().next().unwrap_or_default();
        if c == '/' {
            in_path = true;
        } else if ends_word(c) {
            in_path = false;
        }
        out.push(c);
        i += c.len_utf8();
    }
    if out == text {
        Cow::Borrowed(text)
    } else {
        Cow::Owned(out)
    }
}

/// Characters of names and tokens.
const fn is_word(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.')
}

fn ends_word(c: char) -> bool {
    c.is_whitespace() || matches!(c, '"' | '\\' | '<' | '>')
}

/// Handles the word at `start` and the value it names, if any. Returns where to go on.
fn word(text: &str, start: usize, prompts: Prompts, out: &mut String) -> usize {
    let bytes = text.as_bytes();
    let len = bytes[start..].iter().take_while(|b| is_word(**b)).count();
    let end = start + len;
    let word = &text[start..end];

    if word.starts_with("-----BEGIN")
        && text[end..]
            .split_once("-----")
            .is_some_and(|(label, _)| label.ends_with("PRIVATE KEY"))
    {
        out.push_str(REDACTED);
        let Some(tail) = text[end..].find("-----END") else {
            return text.len();
        };
        let tail = end + tail + "-----END".len();
        return text[tail..]
            .find("-----")
            .map_or(text.len(), |n| tail + n + "-----".len());
    }

    // In `%3Ftoken%3D…` the name follows a percent escape.
    let escaped = start > 0 && bytes[start - 1] == b'%' && len > 2;
    let name = if escaped { &word[2..] } else { word };
    let value = match classify(name, prompts) {
        Some(kind) => value_of(text, end, kind),
        None => quoted_by_serde(text, start, end, prompts),
    };
    if let Some((from, to)) = value {
        out.push_str(&text[start..from]);
        if from < to {
            out.push_str(REDACTED);
        }
        return to;
    }

    push_word(word, out);
    if word.eq_ignore_ascii_case("bearer") || word.eq_ignore_ascii_case("basic") {
        let gap = blanks(&text[end..]);
        let token = end + gap;
        let stop = token + text[token..].find(ends_word).unwrap_or(text.len() - token);
        let credential = &text[token..stop];
        // "Basic" is also an ordinary word; base64 has capitals, digits or padding.
        let encoded = credential.len() >= 8
            && credential
                .bytes()
                .any(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'=');
        if gap > 0 && !credential.is_empty() && (word.len() == "bearer".len() || encoded) {
            out.push_str(&text[end..token]);
            out.push_str(REDACTED);
            return stop;
        }
    }
    end
}

/// Serde errors quote the offending input: `invalid type: string "…", expected …`.
fn quoted_by_serde(
    text: &str,
    start: usize,
    end: usize,
    prompts: Prompts,
) -> Option<(usize, usize)> {
    let before = &text[..start];
    let quotes = prompts == Prompts::Remove
        && &text[start..end] == "string"
        && (before.ends_with("invalid type: ") || before.ends_with("invalid value: "));
    if !quotes {
        return None;
    }
    let (from, slashes, quote) = opening_quote(text, end + blanks(&text[end..]))?;
    Some((from, closing_quote(text, from, slashes, quote).0))
}

/// Writes a word without the secrets that are recognisable by themselves.
fn push_word(word: &str, out: &mut String) {
    for prefix in ["mk_live_", "mk_test_", "mki_"] {
        if let Some(at) = word.find(prefix)
            && word.len() > at + prefix.len()
        {
            out.push_str(&word[..at + prefix.len()]);
            out.push_str(REDACTED);
            return;
        }
    }
    let jwt = word.match_indices("eyJ").map(|(at, _)| at).find(|at| {
        word.len() - at >= 20 && (*at == 0 || !word.as_bytes()[at - 1].is_ascii_alphanumeric())
    });
    if let Some(at) = jwt {
        out.push_str(&word[..at]);
        out.push_str(REDACTED);
        return;
    }
    // Keys of other providers (`api_key_env`).
    if word.starts_with("sk-") && word.len() >= 20 {
        out.push_str(REDACTED);
        return;
    }
    for (n, part) in word.split('.').enumerate() {
        if n > 0 {
            out.push('.');
        }
        out.push_str(if is_opaque(part) { REDACTED } else { part });
    }
}

/// Refresh, CSRF, email and device tokens and the sidecar key are 43 characters of base64url with
/// no prefix. SHA-256 digests and snake_case names have one letter case; model file names have many
/// separators.
fn is_opaque(part: &str) -> bool {
    part.len() >= 40
        && part.bytes().any(|b| b.is_ascii_uppercase())
        && part.bytes().any(|b| b.is_ascii_lowercase())
        && part.bytes().filter(|b| matches!(b, b'-' | b'_')).count() < 8
}

fn blanks(text: &str) -> usize {
    text.len() - text.trim_start().len()
}

/// Finds the value of the name that ends at `end`: its range without quotes.
fn value_of(text: &str, end: usize, kind: Kind) -> Option<(usize, usize)> {
    let mut at = end;
    let mut name_quoted = false;
    if let Some((after, ..)) = opening_quote(text, at) {
        at = after;
        name_quoted = true;
    }
    at += blanks(&text[at..]);
    let rest = &text[at..];
    at += if rest.starts_with("::") {
        return None; // a Rust path
    } else if rest.starts_with("=>") {
        2
    } else if rest.starts_with([':', '=']) {
        1
    } else if rest.starts_with("%3D") || rest.starts_with("%3d") || rest.starts_with("%3A") {
        3
    } else if name_quoted && kind != Kind::Prompt && rest.starts_with(',') {
        1 // `("authorization", "…")`
    } else {
        return None;
    };
    at += blanks(&text[at..]);
    if at == text.len() {
        return None;
    }
    if let Some((from, slashes, quote)) = opening_quote(text, at) {
        return Some((from, closing_quote(text, from, slashes, quote).0));
    }
    let rest = &text[at..];
    if rest.starts_with(REDACTED) {
        return Some((at, at)); // a `Secret`
    }
    let literal = rest
        .find([',', '}', ']', ')'])
        .map_or(rest, |n| &rest[..n])
        .trim_end();
    let number = name_quoted && kind == Kind::Prompt && literal.parse::<f64>().is_ok();
    if number || matches!(literal, "null" | "None" | "true" | "false") {
        return Some((at, at));
    }
    if let Some(open) = bracket(rest) {
        return Some((at, closing_bracket(text, at + open)));
    }
    let len = match kind {
        Kind::Token => {
            let stop = |c: char| {
                c.is_whitespace() || matches!(c, ',' | ';' | '&' | ')' | '}' | ']' | '"' | '\\')
            };
            let mut len = rest.find(stop).unwrap_or(rest.len());
            if ["bearer", "basic"].contains(&rest[..len].to_ascii_lowercase().as_str()) {
                len += blanks(&rest[len..]);
                len += rest[len..].find(stop).unwrap_or(rest.len() - len);
            }
            len
        }
        Kind::Header => rest.find(['\r', '\n']).unwrap_or(rest.len()),
        Kind::Password | Kind::Prompt => rest.len(),
    };
    Some((at, at + len))
}

/// Where the bracket of `[…]`, `{…}`, `Some(…)` or `Name { … }` is, if the value starts like that.
fn bracket(value: &str) -> Option<usize> {
    let name = value
        .bytes()
        .take_while(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b':'))
        .count();
    let gap = usize::from(name > 0 && value[name..].starts_with(" {"));
    value[name + gap..]
        .starts_with(['[', '{', '('])
        .then_some(name + gap)
}

/// The end of the region that opens at `open`, or of the text if it never closes.
fn closing_bracket(text: &str, open: usize) -> usize {
    let bytes = text.as_bytes();
    let mut depth = 0_usize;
    let mut i = open;
    while i < bytes.len() {
        match bytes[i] {
            b'[' | b'{' | b'(' => depth += 1,
            b']' | b'}' | b')' => {
                depth -= 1;
                if depth == 0 {
                    return i + 1;
                }
            }
            b'"' | b'\\' => {
                if let Some((from, slashes, b'"')) = opening_quote(text, i) {
                    i = closing_quote(text, from, slashes, b'"').1;
                    continue;
                }
            }
            _ => {}
        }
        i += 1;
    }
    text.len()
}

/// A quote at `at`, perhaps escaped by an outer string: (after it, its backslashes, the quote).
fn opening_quote(text: &str, at: usize) -> Option<(usize, usize, u8)> {
    let bytes = &text.as_bytes()[at..];
    let slashes = bytes.iter().take_while(|b| **b == b'\\').count();
    let quote = *bytes.get(slashes)?;
    matches!(quote, b'"' | b'\'' | b'`').then_some((at + slashes + 1, slashes, quote))
}

/// The end of the quoted value that starts at `from`, and the position after its closing quote.
/// Deeper escaped quotes belong to the value. Without a closing quote it ends with the text.
fn closing_quote(text: &str, from: usize, slashes: usize, quote: u8) -> (usize, usize) {
    let mut run = 0;
    for (i, b) in text.bytes().enumerate().skip(from) {
        if b == b'\\' {
            run += 1;
            continue;
        }
        if b == quote {
            if slashes == 0 && run % 2 == 0 {
                return (i, i + 1);
            }
            if slashes > 0 && run <= slashes {
                return (i - run, i + 1);
            }
        }
        run = 0;
    }
    (text.len(), text.len())
}

#[cfg(test)]
#[path = "tests/redact.rs"]
mod tests;
