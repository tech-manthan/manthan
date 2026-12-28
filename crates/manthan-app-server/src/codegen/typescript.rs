//! TypeScript: interfaces, string-literal unions and discriminated unions on `type`, with the
//! method table as typed maps (`ClientRequests`, `ServerRequests`, ...) for the SDK.

use std::fmt::Write as _;

use super::{Def, Field, HEADER, Model, Named, Ty, doc_lines, screaming, variant_name};

fn ty(t: &Ty) -> String {
    match t {
        Ty::Any => "unknown".to_owned(),
        Ty::String => "string".to_owned(),
        Ty::Integer | Ty::Number => "number".to_owned(),
        Ty::Boolean => "boolean".to_owned(),
        Ty::Ref(name) => name.clone(),
        Ty::Array(inner) => match **inner {
            Ty::Nullable(_) | Ty::Union(_) => format!("Array<{}>", ty(inner)),
            _ => format!("{}[]", ty(inner)),
        },
        Ty::Nullable(inner) => format!("{} | null", ty(inner)),
        Ty::Union(list) => list.iter().map(ty).collect::<Vec<_>>().join(" | "),
    }
}

fn key(name: &str) -> String {
    let ident = name
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    if ident {
        name.to_owned()
    } else {
        format!("{name:?}")
    }
}

fn doc(text: Option<&str>, indent: &str) -> String {
    match text {
        None => String::new(),
        Some(text) => {
            let text = text.replace("*/", "*\\/");
            if text.lines().count() == 1 {
                return format!("{indent}/** {text} */\n");
            }
            let body = doc_lines(Some(&text), &format!("{indent} * "));
            format!("{indent}/**\n{body}{indent} */\n")
        }
    }
}

fn fields(out: &mut String, fields: &[Field]) {
    for f in fields {
        out.push_str(&doc(f.description.as_deref(), "  "));
        let opt = if f.required { "" } else { "?" };
        let _ = writeln!(out, "  {}{opt}: {};", key(&f.name), ty(&f.ty));
    }
}

fn open_note(open: bool) -> &'static str {
    if open {
        "\n\nOpen: later minor versions may add values; treat unknown ones as such, do not fail."
    } else {
        ""
    }
}

#[allow(clippy::too_many_lines)] // one arm per kind of definition
fn def(out: &mut String, n: &Named) {
    match &n.def {
        Def::Alias { ty: t, pattern } => {
            let mut text = n.description.clone().unwrap_or_default();
            if let Some(p) = pattern {
                let _ = write!(text, "\n\nPattern: `{p}`.");
            }
            out.push_str(&doc(Some(text.trim()), ""));
            let _ = writeln!(out, "export type {} = {};", n.name, ty(t));
        }
        Def::Struct { fields: list } => {
            out.push_str(&doc(n.description.as_deref(), ""));
            if list.is_empty() {
                let _ = writeln!(out, "export type {} = Record<string, never>;", n.name);
            } else {
                let _ = writeln!(out, "export interface {} {{", n.name);
                fields(out, list);
                out.push_str("}\n");
            }
        }
        Def::StringEnum { values, open } => {
            let text = format!(
                "{}{}",
                n.description.as_deref().unwrap_or(""),
                open_note(*open)
            );
            let mut body = text.trim().to_owned();
            for (v, d) in values {
                if let Some(d) = d {
                    let _ = write!(body, "\n- `{v}`: {}", d.replace('\n', " "));
                }
            }
            out.push_str(&doc(Some(&body), ""));
            let list: Vec<String> = values.iter().map(|(v, _)| format!("{v:?}")).collect();
            let _ = writeln!(out, "export type {} = {};", n.name, list.join(" | "));
            let _ = writeln!(
                out,
                "/** Every value of {} this version knows. */\nexport const {}_VALUES = [{}] as const;",
                n.name,
                screaming(&n.name),
                list.join(", ")
            );
        }
        Def::Tagged {
            common,
            variants,
            open,
        } => {
            let has_common = !common.is_empty();
            if has_common {
                let _ = writeln!(
                    out,
                    "/** The fields every {} has, whatever its `type`. */\nexport interface {}Common {{",
                    n.name, n.name
                );
                fields(out, common);
                out.push_str("}\n");
            }
            let mut names = Vec::new();
            for v in variants {
                let vname = variant_name(&n.name, &v.tag);
                out.push_str(&doc(v.description.as_deref(), ""));
                let mut parents = Vec::new();
                if has_common {
                    parents.push(format!("{}Common", n.name));
                }
                if let Some(base) = &v.base {
                    parents.push(base.clone());
                }
                let extends = if parents.is_empty() {
                    String::new()
                } else {
                    format!(" extends {}", parents.join(", "))
                };
                let _ = writeln!(out, "export interface {vname}{extends} {{");
                let _ = writeln!(out, "  type: {:?};", v.tag);
                fields(out, &v.fields);
                out.push_str("}\n");
                names.push(vname);
            }
            let text = format!(
                "{}{}",
                n.description.as_deref().unwrap_or(""),
                open_note(*open)
            );
            out.push_str(&doc(Some(text.trim()), ""));
            let _ = writeln!(
                out,
                "export type {} =\n  | {};",
                n.name,
                names.join("\n  | ")
            );
            let tags: Vec<String> = variants.iter().map(|v| format!("{:?}", v.tag)).collect();
            let _ = writeln!(
                out,
                "/** Every `type` of {} this version knows. */\nexport const {}_TYPES = [{}] as const;",
                n.name,
                screaming(&n.name),
                tags.join(", ")
            );
        }
    }
    out.push('\n');
}

fn method_map(
    out: &mut String,
    model: &Model,
    name: &str,
    direction: &str,
    kind: &str,
    doc_text: &str,
) {
    let _ = writeln!(out, "/** {doc_text} */\nexport interface {name} {{");
    for m in model
        .methods
        .iter()
        .filter(|m| m.direction == direction && m.kind == kind)
    {
        match &m.result {
            Some(result) if kind == "request" => {
                let _ = writeln!(
                    out,
                    "  {:?}: {{ params: {}; result: {result} }};",
                    m.name, m.params
                );
            }
            _ => {
                let _ = writeln!(out, "  {:?}: {};", m.name, m.params);
            }
        }
    }
    out.push_str("}\n\n");
}

/// The TypeScript file.
#[must_use]
pub fn typescript(model: &Model) -> String {
    let mut out = format!("// {HEADER}\n\n");
    let _ = writeln!(
        out,
        "/** The protocol version these types describe (`MAJOR.MINOR`). */\nexport const PROTOCOL_VERSION = {:?};\n",
        model.version
    );
    for n in &model.defs {
        def(&mut out, n);
    }
    out.push_str("/** JSON-RPC error codes by name. */\nexport const ERROR_CODES = {\n");
    for (name, code) in &model.error_codes {
        let _ = writeln!(out, "  {name}: {code},");
    }
    out.push_str("} as const;\n/** The name of an error code. */\nexport type ErrorCodeName = keyof typeof ERROR_CODES;\n\n");
    method_map(
        &mut out,
        model,
        "ClientRequests",
        "client_to_server",
        "request",
        "Requests the client sends: params and result per method.",
    );
    method_map(
        &mut out,
        model,
        "ClientNotifications",
        "client_to_server",
        "notification",
        "Notifications the client sends: params per method.",
    );
    method_map(
        &mut out,
        model,
        "ServerRequests",
        "server_to_client",
        "request",
        "Requests the server sends (the client answers): params and result per method.",
    );
    method_map(
        &mut out,
        model,
        "ServerNotifications",
        "server_to_client",
        "notification",
        "Notifications the server sends: params per method.",
    );
    while out.ends_with("\n\n") {
        out.pop();
    }
    out
}
