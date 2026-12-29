//! Syntax colours for code in diffs (`ui.syntax_highlight`): a small line-by-line scanner that
//! knows keywords, strings, comments, numbers and type names of the common languages, picked by
//! the file's extension. A line is coloured on its own (a string or comment that spans lines is
//! coloured where it starts), which is what a diff hunk allows anyway.

use ratatui::style::Style;
use ratatui::text::Span;

use super::theme::Theme;

/// A language the scanner knows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Lang {
    /// Rust.
    Rust,
    /// Python.
    Python,
    /// JavaScript and TypeScript.
    Script,
    /// Go.
    Go,
    /// C, C++, Java, Kotlin, Swift, C#.
    CFamily,
    /// Shell scripts.
    Shell,
    /// Ruby.
    Ruby,
    /// TOML, YAML, INI.
    Config,
    /// JSON.
    Json,
    /// SQL.
    Sql,
    /// Lua.
    Lua,
}

/// The language of `path`, by its extension or name.
pub fn lang_for(path: &str) -> Option<Lang> {
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    if matches!(name, "Makefile" | "Dockerfile" | ".bashrc" | ".zshrc") {
        return Some(Lang::Shell);
    }
    let ext = name.rsplit_once('.')?.1.to_ascii_lowercase();
    Some(match ext.as_str() {
        "rs" => Lang::Rust,
        "py" | "pyi" => Lang::Python,
        "js" | "jsx" | "ts" | "tsx" | "mjs" | "cjs" => Lang::Script,
        "go" => Lang::Go,
        "c" | "h" | "cc" | "cpp" | "hpp" | "java" | "kt" | "kts" | "swift" | "cs" => Lang::CFamily,
        "sh" | "bash" | "zsh" => Lang::Shell,
        "rb" => Lang::Ruby,
        "toml" | "yaml" | "yml" | "ini" | "cfg" => Lang::Config,
        "json" | "jsonc" => Lang::Json,
        "sql" => Lang::Sql,
        "lua" => Lang::Lua,
        _ => return None,
    })
}

/// The language of a unified diff: from its `+++ b/path` (or `diff --git`) header.
pub fn lang_of_diff(diff: &str) -> Option<Lang> {
    diff.lines().find_map(|l| {
        let path = l
            .strip_prefix("+++ ")
            .map(|p| p.strip_prefix("b/").unwrap_or(p))
            .or_else(|| {
                l.strip_prefix("diff --git ")
                    .and_then(|r| r.rsplit(' ').next())
            })?;
        lang_for(path.trim())
    })
}

const RUST: &[&str] = &[
    "as", "async", "await", "break", "const", "continue", "crate", "dyn", "else", "enum", "extern",
    "false", "fn", "for", "if", "impl", "in", "let", "loop", "match", "mod", "move", "mut", "pub",
    "ref", "return", "self", "Self", "static", "struct", "super", "trait", "true", "type",
    "unsafe", "use", "where", "while",
];
const PYTHON: &[&str] = &[
    "and", "as", "assert", "async", "await", "break", "class", "continue", "def", "del", "elif",
    "else", "except", "False", "finally", "for", "from", "global", "if", "import", "in", "is",
    "lambda", "None", "nonlocal", "not", "or", "pass", "raise", "return", "self", "True", "try",
    "while", "with", "yield",
];
const SCRIPT: &[&str] = &[
    "async",
    "await",
    "break",
    "case",
    "catch",
    "class",
    "const",
    "continue",
    "default",
    "delete",
    "else",
    "export",
    "extends",
    "false",
    "finally",
    "for",
    "from",
    "function",
    "if",
    "import",
    "in",
    "instanceof",
    "interface",
    "let",
    "new",
    "null",
    "of",
    "return",
    "static",
    "super",
    "switch",
    "this",
    "throw",
    "true",
    "try",
    "type",
    "typeof",
    "undefined",
    "var",
    "void",
    "while",
    "yield",
];
const GO: &[&str] = &[
    "break",
    "case",
    "chan",
    "const",
    "continue",
    "default",
    "defer",
    "else",
    "false",
    "for",
    "func",
    "go",
    "goto",
    "if",
    "import",
    "interface",
    "map",
    "nil",
    "package",
    "range",
    "return",
    "select",
    "struct",
    "switch",
    "true",
    "type",
    "var",
];
const CFAMILY: &[&str] = &[
    "auto",
    "bool",
    "break",
    "case",
    "catch",
    "char",
    "class",
    "const",
    "continue",
    "default",
    "delete",
    "do",
    "double",
    "else",
    "enum",
    "extends",
    "false",
    "final",
    "float",
    "for",
    "fun",
    "func",
    "if",
    "implements",
    "import",
    "int",
    "interface",
    "let",
    "long",
    "namespace",
    "new",
    "null",
    "nullptr",
    "override",
    "package",
    "private",
    "protected",
    "public",
    "return",
    "short",
    "static",
    "struct",
    "switch",
    "this",
    "throw",
    "true",
    "try",
    "typedef",
    "val",
    "var",
    "void",
    "while",
];
const SHELL: &[&str] = &[
    "case", "do", "done", "elif", "else", "esac", "export", "fi", "for", "function", "if", "in",
    "local", "then", "until", "while",
];
const RUBY: &[&str] = &[
    "begin", "class", "def", "do", "else", "elsif", "end", "ensure", "false", "if", "module",
    "nil", "require", "rescue", "return", "self", "true", "unless", "until", "while", "yield",
];
const CONFIG: &[&str] = &["true", "false", "null", "yes", "no"];
const SQL: &[&str] = &[
    "and", "as", "by", "create", "delete", "from", "group", "insert", "into", "join", "left",
    "not", "null", "on", "or", "order", "select", "set", "table", "update", "values", "where",
];
const LUA: &[&str] = &[
    "and", "break", "do", "else", "elseif", "end", "false", "for", "function", "if", "in", "local",
    "nil", "not", "or", "repeat", "return", "then", "true", "until", "while",
];

impl Lang {
    fn keywords(self) -> &'static [&'static str] {
        match self {
            Self::Rust => RUST,
            Self::Python => PYTHON,
            Self::Script => SCRIPT,
            Self::Go => GO,
            Self::CFamily => CFAMILY,
            Self::Shell => SHELL,
            Self::Ruby => RUBY,
            Self::Config | Self::Json => CONFIG,
            Self::Sql => SQL,
            Self::Lua => LUA,
        }
    }

    /// The line comment starter.
    fn line_comment(self) -> &'static str {
        match self {
            Self::Python | Self::Shell | Self::Ruby | Self::Config => "#",
            Self::Sql | Self::Lua => "--",
            Self::Json => "\u{0}",
            _ => "//",
        }
    }

    fn block_comments(self) -> bool {
        matches!(
            self,
            Self::Rust | Self::Script | Self::Go | Self::CFamily | Self::Sql
        )
    }

    fn case_insensitive(self) -> bool {
        self == Self::Sql
    }

    /// Capitalised words are type names.
    fn types_capitalised(self) -> bool {
        matches!(
            self,
            Self::Rust | Self::Script | Self::Go | Self::CFamily | Self::Python
        )
    }
}

/// `code` (one line) as spans: syntax colours over `base` (the diff's added/removed colour
/// stays on plain text, so a highlighted diff still reads as a diff).
pub fn spans(code: &str, lang: Lang, theme: &Theme, base: Style) -> Vec<Span<'static>> {
    let chars: Vec<char> = code.chars().collect();
    let mut out: Vec<Span<'static>> = Vec::new();
    let mut plain = String::new();
    let flush = |plain: &mut String, out: &mut Vec<Span<'static>>| {
        if !plain.is_empty() {
            out.push(Span::styled(std::mem::take(plain), base));
        }
    };
    let comment = lang.line_comment();
    let starts = |i: usize, s: &str| {
        let s: Vec<char> = s.chars().collect();
        chars.len() >= i + s.len() && chars[i..i + s.len()] == s[..]
    };
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if starts(i, comment) {
            flush(&mut plain, &mut out);
            out.push(Span::styled(
                chars[i..].iter().collect::<String>(),
                theme.comment,
            ));
            break;
        }
        if lang.block_comments() && starts(i, "/*") {
            flush(&mut plain, &mut out);
            let end = (i + 2..chars.len().saturating_sub(1))
                .find(|&j| chars[j] == '*' && chars[j + 1] == '/')
                .map_or(chars.len(), |j| j + 2);
            out.push(Span::styled(
                chars[i..end].iter().collect::<String>(),
                theme.comment,
            ));
            i = end;
            continue;
        }
        let quote = matches!(c, '"' | '`') || (c == '\'' && lang != Lang::Rust);
        if quote {
            flush(&mut plain, &mut out);
            let mut j = i + 1;
            while j < chars.len() && chars[j] != c {
                if chars[j] == '\\' {
                    j += 1;
                }
                j += 1;
            }
            let end = (j + 1).min(chars.len());
            out.push(Span::styled(
                chars[i..end].iter().collect::<String>(),
                theme.string,
            ));
            i = end;
            continue;
        }
        if c.is_alphanumeric() || c == '_' {
            let mut j = i;
            while j < chars.len() && (chars[j].is_alphanumeric() || chars[j] == '_') {
                j += 1;
            }
            let word: String = chars[i..j].iter().collect();
            let style = if c.is_ascii_digit() {
                Some(theme.number)
            } else if is_keyword(lang, &word) {
                Some(theme.keyword)
            } else if lang.types_capitalised() && c.is_uppercase() {
                Some(theme.type_name)
            } else {
                None
            };
            match style {
                Some(s) => {
                    flush(&mut plain, &mut out);
                    out.push(Span::styled(word, s));
                }
                None => plain.push_str(&word),
            }
            i = j;
            continue;
        }
        plain.push(c);
        i += 1;
    }
    flush(&mut plain, &mut out);
    out
}

fn is_keyword(lang: Lang, word: &str) -> bool {
    if lang.case_insensitive() {
        let lower = word.to_ascii_lowercase();
        lang.keywords().contains(&lower.as_str())
    } else {
        lang.keywords().contains(&word)
    }
}

#[cfg(test)]
mod tests {
    use ratatui::style::Color;

    use super::*;

    fn parts(code: &str, lang: Lang) -> Vec<(String, &'static str)> {
        let theme = Theme::new(true);
        let name = |s: Style| {
            if s == theme.keyword {
                "kw"
            } else if s == theme.string {
                "str"
            } else if s == theme.comment {
                "com"
            } else if s == theme.number {
                "num"
            } else if s == theme.type_name {
                "ty"
            } else {
                "-"
            }
        };
        spans(code, lang, &theme, Style::default().fg(Color::Green))
            .into_iter()
            .map(|s| (s.content.to_string(), name(s.style)))
            .collect()
    }

    #[test]
    fn languages_by_extension_and_diff_header() {
        assert_eq!(lang_for("src/main.rs"), Some(Lang::Rust));
        assert_eq!(lang_for("a/b/App.TSX"), Some(Lang::Script));
        assert_eq!(lang_for("Makefile"), Some(Lang::Shell));
        assert_eq!(lang_for("README"), None);
        assert_eq!(lang_for("notes.txt"), None);
        assert_eq!(
            lang_of_diff("diff --git a/x.py b/x.py\n--- a/x.py\n+++ b/x.py\n@@"),
            Some(Lang::Python)
        );
        assert_eq!(lang_of_diff("--- before\n+++ after\n"), None);
    }

    #[test]
    fn rust_line() {
        assert_eq!(
            parts("let x: Vec<u8> = \"a\\\"b\".into(); // done", Lang::Rust),
            [
                ("let".into(), "kw"),
                (" x: ".into(), "-"),
                ("Vec".into(), "ty"),
                ("<u8> = ".into(), "-"),
                ("\"a\\\"b\"".into(), "str"),
                (".into(); ".into(), "-"),
                ("// done".into(), "com"),
            ]
        );
        // A lifetime is not a string.
        assert!(
            parts("fn f<'a>(x: &'a str)", Lang::Rust)
                .iter()
                .all(|(_, k)| *k != "str")
        );
    }

    #[test]
    fn other_languages() {
        assert_eq!(
            parts("def f(n=10):  # x", Lang::Python),
            [
                ("def".into(), "kw"),
                (" f(n=".into(), "-"),
                ("10".into(), "num"),
                ("):  ".into(), "-"),
                ("# x".into(), "com"),
            ]
        );
        assert_eq!(
            parts("SELECT a /* c */ FROM t", Lang::Sql),
            [
                ("SELECT".into(), "kw"),
                (" a ".into(), "-"),
                ("/* c */".into(), "com"),
                (" ".into(), "-"),
                ("FROM".into(), "kw"),
                (" t".into(), "-"),
            ]
        );
        // An unclosed string or comment runs to the end of the line.
        assert_eq!(parts("x = 'abc", Lang::Shell)[1], ("'abc".into(), "str"));
        assert_eq!(parts("a /* b", Lang::Go)[1], ("/* b".into(), "com"));
        assert_eq!(parts("", Lang::Json), Vec::<(String, &str)>::new());
        assert_eq!(
            parts("{\"a\": true}", Lang::Json)[1],
            ("\"a\"".into(), "str")
        );
    }
}
