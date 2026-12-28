//! Kotlin for kotlinx.serialization: data classes, enum classes, and sealed interfaces with a
//! `type` class discriminator. Decode with
//! `Json { ignoreUnknownKeys = true; explicitNulls = false }`.

use std::fmt::Write as _;

use serde_json::Value;

use super::{Def, Field, HEADER, Model, Named, Ty, camel, doc_lines, screaming, variant_name};

const KEYWORDS: &[&str] = &[
    "as",
    "break",
    "class",
    "continue",
    "do",
    "else",
    "false",
    "for",
    "fun",
    "if",
    "in",
    "interface",
    "is",
    "null",
    "object",
    "package",
    "return",
    "super",
    "this",
    "throw",
    "true",
    "try",
    "typealias",
    "typeof",
    "val",
    "var",
    "when",
    "while",
];

fn ty(t: &Ty) -> String {
    match t {
        Ty::Any => "JsonElement".to_owned(),
        Ty::String => "String".to_owned(),
        Ty::Integer => "Long".to_owned(),
        Ty::Number => "Double".to_owned(),
        Ty::Boolean => "Boolean".to_owned(),
        Ty::Ref(name) => name.clone(),
        Ty::Array(inner) => format!("List<{}>", ty(inner)),
        Ty::Nullable(inner) => format!("{}?", ty(inner)),
        Ty::Union(list) => {
            if list
                .iter()
                .all(|t| matches!(t, Ty::String | Ty::Integer | Ty::Number | Ty::Boolean))
            {
                "JsonPrimitive".to_owned()
            } else {
                "JsonElement".to_owned()
            }
        }
    }
}

fn ident(name: &str) -> String {
    let c = camel(name);
    if KEYWORDS.contains(&c.as_str()) {
        format!("`{c}`")
    } else {
        c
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

/// The parameter declaration of one field, with its default when it may be absent.
fn param(f: &Field, overriding: bool) -> String {
    let kotlin_ty = ty(&f.ty);
    let declared = if f.required {
        kotlin_ty
    } else {
        match (&f.ty, &f.default) {
            (Ty::Nullable(_), _) => format!("{kotlin_ty} = null"),
            (Ty::Boolean, Some(Value::Bool(b))) => format!("{kotlin_ty} = {b}"),
            (Ty::Integer, Some(Value::Number(n))) => format!("{kotlin_ty} = {n}"),
            (Ty::Array(_), _) => format!("{kotlin_ty} = emptyList()"),
            _ => format!("{kotlin_ty}? = null"),
        }
    };
    let modifier = if overriding { "override " } else { "" };
    format!(
        "    @SerialName({:?}) {modifier}val {}: {declared},",
        f.name,
        ident(&f.name)
    )
}

fn params(out: &mut String, fields: &[(&Field, bool)]) {
    for (f, overriding) in fields {
        out.push_str(&doc(f.description.as_deref(), "    "));
        out.push_str(&param(f, *overriding));
        out.push('\n');
    }
}

fn def(out: &mut String, model: &Model, n: &Named) {
    match &n.def {
        Def::Alias { ty: t, pattern } => {
            let mut text = n.description.clone().unwrap_or_default();
            if let Some(p) = pattern {
                let _ = write!(text, "\n\nPattern: `{p}`.");
            }
            out.push_str(&doc(Some(text.trim()), ""));
            let _ = writeln!(out, "typealias {} = {}", n.name, ty(t));
        }
        Def::Struct { fields } => {
            out.push_str(&doc(n.description.as_deref(), ""));
            if fields.is_empty() {
                let _ = writeln!(out, "@Serializable\ndata object {}", n.name);
            } else {
                let _ = writeln!(out, "@Serializable\ndata class {}(", n.name);
                let list: Vec<(&Field, bool)> = fields.iter().map(|f| (f, false)).collect();
                params(out, &list);
                out.push_str(")\n");
            }
        }
        Def::StringEnum { values, open } => {
            let mut text = n.description.clone().unwrap_or_default();
            if *open {
                text.push_str("\n\nOpen: later minor versions may add values.");
            }
            out.push_str(&doc(Some(text.trim()), ""));
            let _ = writeln!(out, "@Serializable\nenum class {} {{", n.name);
            for (v, d) in values {
                out.push_str(&doc(d.as_deref(), "    "));
                let _ = writeln!(out, "    @SerialName({v:?}) {},", screaming(v));
            }
            out.push_str("}\n");
        }
        Def::Tagged {
            common,
            variants,
            open,
        } => {
            let mut text = n.description.clone().unwrap_or_default();
            if *open {
                text.push_str("\n\nOpen: later minor versions may add variants.");
            }
            out.push_str(&doc(Some(text.trim()), ""));
            let _ = writeln!(
                out,
                "@Serializable\n@JsonClassDiscriminator(\"type\")\nsealed interface {} {{",
                n.name
            );
            for f in common {
                out.push_str(&doc(f.description.as_deref(), "    "));
                let _ = writeln!(out, "    val {}: {}", ident(&f.name), ty(&f.ty));
            }
            out.push_str("}\n\n");
            for v in variants {
                let vname = variant_name(&n.name, &v.tag);
                out.push_str(&doc(v.description.as_deref(), ""));
                let mut list: Vec<(&Field, bool)> = common.iter().map(|f| (f, true)).collect();
                if let Some(base) = &v.base {
                    list.extend(model.struct_fields(base).iter().map(|f| (f, false)));
                }
                list.extend(v.fields.iter().map(|f| (f, false)));
                if list.is_empty() {
                    let _ = writeln!(
                        out,
                        "@Serializable\n@SerialName({:?})\ndata object {vname} : {}\n",
                        v.tag, n.name
                    );
                } else {
                    let _ = writeln!(
                        out,
                        "@Serializable\n@SerialName({:?})\ndata class {vname}(",
                        v.tag
                    );
                    params(out, &list);
                    let _ = writeln!(out, ") : {}\n", n.name);
                }
            }
            out.pop();
        }
    }
    out.push('\n');
}

/// The Kotlin file.
#[must_use]
pub fn kotlin(model: &Model) -> String {
    let mut out = format!("// {HEADER}\n\n");
    out.push_str(
        "@file:OptIn(ExperimentalSerializationApi::class)\n\npackage dev.manthan.agent\n\n\
         import kotlinx.serialization.ExperimentalSerializationApi\n\
         import kotlinx.serialization.SerialName\n\
         import kotlinx.serialization.Serializable\n\
         import kotlinx.serialization.json.JsonClassDiscriminator\n\
         import kotlinx.serialization.json.JsonElement\n\
         import kotlinx.serialization.json.JsonPrimitive\n\n",
    );
    let _ = writeln!(
        out,
        "/** The protocol version these types describe (`MAJOR.MINOR`). */\nconst val PROTOCOL_VERSION: String = {:?}\n",
        model.version
    );
    for n in &model.defs {
        def(&mut out, model, n);
    }
    out.push_str("/** JSON-RPC error codes by name. */\nobject ErrorCodes {\n");
    for (name, code) in &model.error_codes {
        let _ = writeln!(out, "    const val {}: Int = {code}", screaming(name));
    }
    out.push_str("}\n\n/** Method names. */\nobject Methods {\n");
    let mut seen = std::collections::BTreeSet::new();
    for m in &model.methods {
        if seen.insert(m.name.clone()) {
            let _ = writeln!(
                out,
                "    const val {}: String = {:?}",
                screaming(&m.name),
                m.name
            );
        }
    }
    out.push_str("}\n");
    out
}
