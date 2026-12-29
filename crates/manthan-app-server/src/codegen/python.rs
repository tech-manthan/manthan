//! Python: `TypedDict`s (the wire JSON as plain dicts), `Literal` unions for string enums and
//! `Union`s of tagged `TypedDict`s for internally tagged enums. Standard library only
//! (Python 3.11 or newer for `NotRequired`).

use std::fmt::Write as _;

use super::{
    CodegenError, Def, Field, HEADER, Model, Named, Ty, doc_lines, screaming, variant_name,
};

const KEYWORDS: &[&str] = &[
    "False", "None", "True", "and", "as", "assert", "async", "await", "break", "class", "continue",
    "def", "del", "elif", "else", "except", "finally", "for", "from", "global", "if", "import",
    "in", "is", "lambda", "nonlocal", "not", "or", "pass", "raise", "return", "try", "while",
    "with", "yield",
];

fn ty(t: &Ty) -> String {
    match t {
        Ty::Any => "Any".to_owned(),
        Ty::String => "str".to_owned(),
        Ty::Integer => "int".to_owned(),
        Ty::Number => "float".to_owned(),
        Ty::Boolean => "bool".to_owned(),
        Ty::Ref(name) => name.clone(),
        Ty::Array(inner) => format!("list[{}]", ty(inner)),
        Ty::Nullable(inner) => format!("{} | None", ty(inner)),
        Ty::Union(list) => list.iter().map(ty).collect::<Vec<_>>().join(" | "),
    }
}

fn docstring(text: Option<&str>, indent: &str) -> String {
    match text {
        None => String::new(),
        Some(text) => {
            let text = text.replace('\\', "\\\\").replace("\"\"\"", "\\\"\\\"\\\"");
            let mut lines = text.lines();
            let first = lines.next().unwrap_or_default();
            let rest: Vec<&str> = lines.collect();
            if rest.is_empty() {
                format!("{indent}\"\"\"{first}\"\"\"\n")
            } else {
                let body = doc_lines(Some(&rest.join("\n")), indent);
                format!("{indent}\"\"\"{first}\n{body}{indent}\"\"\"\n")
            }
        }
    }
}

fn comment(text: Option<&str>, indent: &str) -> String {
    doc_lines(text, &format!("{indent}# "))
}

fn field_lines(out: &mut String, owner: &str, fields: &[Field]) -> Result<(), CodegenError> {
    for f in fields {
        if KEYWORDS.contains(&f.name.as_str()) {
            return Err(CodegenError {
                path: format!("$defs/{owner}/properties/{}", f.name),
                message: "a field named like a Python keyword cannot be a TypedDict class field"
                    .to_owned(),
            });
        }
        out.push_str(&comment(f.description.as_deref(), "    "));
        let t = ty(&f.ty);
        if f.required {
            let _ = writeln!(out, "    {}: {t}", f.name);
        } else {
            let _ = writeln!(out, "    {}: NotRequired[{t}]", f.name);
        }
    }
    Ok(())
}

fn class(
    out: &mut String,
    name: &str,
    parents: &[String],
    doc: Option<&str>,
    tag: Option<&str>,
    fields: &[Field],
) -> Result<(), CodegenError> {
    let parents = if parents.is_empty() {
        "TypedDict".to_owned()
    } else {
        parents.join(", ")
    };
    let _ = writeln!(out, "class {name}({parents}):");
    out.push_str(&docstring(doc, "    "));
    if let Some(tag) = tag {
        let _ = writeln!(out, "    type: Literal[{tag:?}]");
    }
    field_lines(out, name, fields)?;
    if doc.is_none() && tag.is_none() && fields.is_empty() {
        out.push_str("    pass\n");
    }
    out.push_str("\n\n");
    Ok(())
}

fn simple(out: &mut String, n: &Named) {
    match &n.def {
        Def::Alias { ty: t, pattern } => {
            out.push_str(&comment(n.description.as_deref(), ""));
            if let Some(p) = pattern {
                let _ = writeln!(out, "# Pattern: `{p}`.");
            }
            let _ = writeln!(out, "{} = {}\n", n.name, ty(t));
        }
        Def::StringEnum { values, open } => {
            out.push_str(&comment(n.description.as_deref(), ""));
            if *open {
                out.push_str("# Open: later minor versions may add values.\n");
            }
            let list: Vec<String> = values.iter().map(|(v, _)| format!("{v:?}")).collect();
            let _ = writeln!(out, "{} = Literal[{}]", n.name, list.join(", "));
            let _ = writeln!(
                out,
                "{}_VALUES: tuple[str, ...] = ({},)\n",
                screaming(&n.name),
                list.join(", ")
            );
        }
        _ => {}
    }
}

/// The Python module.
pub fn python(model: &Model) -> Result<String, CodegenError> {
    let mut out = format!("# {HEADER}\n");
    out.push_str(
        "\"\"\"Types of the Manthan app-server protocol: the wire JSON as plain dicts.\"\"\"\n\n\
         from __future__ import annotations\n\n\
         from typing import Any, Literal, NotRequired, TypedDict, Union\n\n",
    );
    let _ = writeln!(
        out,
        "PROTOCOL_VERSION = {:?}\n\"\"\"The protocol version these types describe (`MAJOR.MINOR`).\"\"\"\n",
        model.version
    );
    for n in &model.defs {
        simple(&mut out, n);
    }
    out.push('\n');
    for n in &model.defs {
        if let Def::Struct { fields } = &n.def {
            class(
                &mut out,
                &n.name,
                &[],
                n.description.as_deref(),
                None,
                fields,
            )?;
        }
    }
    for n in &model.defs {
        let Def::Tagged {
            common,
            variants,
            open,
        } = &n.def
        else {
            continue;
        };
        let common_name = format!("{}Common", n.name);
        if !common.is_empty() {
            let doc = format!("The fields every {} has, whatever its `type`.", n.name);
            class(&mut out, &common_name, &[], Some(&doc), None, common)?;
        }
        let mut names = Vec::new();
        for v in variants {
            let vname = variant_name(&n.name, &v.tag);
            let mut parents = Vec::new();
            if !common.is_empty() {
                parents.push(common_name.clone());
            }
            if let Some(base) = &v.base {
                parents.push(base.clone());
            }
            class(
                &mut out,
                &vname,
                &parents,
                v.description.as_deref(),
                Some(&v.tag),
                &v.fields,
            )?;
            names.push(vname);
        }
        out.push_str(&comment(n.description.as_deref(), ""));
        if *open {
            out.push_str("# Open: later minor versions may add variants.\n");
        }
        let _ = writeln!(
            out,
            "{} = Union[\n    {},\n]",
            n.name,
            names.join(",\n    ")
        );
        let tags: Vec<String> = variants.iter().map(|v| format!("{:?}", v.tag)).collect();
        let _ = writeln!(
            out,
            "{}_TYPES: tuple[str, ...] = ({},)\n\n",
            screaming(&n.name),
            tags.join(", ")
        );
    }
    out.push_str("ERROR_CODES: dict[str, int] = {\n");
    for (name, code) in &model.error_codes {
        let _ = writeln!(out, "    {name:?}: {code},");
    }
    out.push_str("}\n\"\"\"JSON-RPC error codes by name.\"\"\"\n\n");
    out.push_str("METHODS: tuple[dict[str, str | None], ...] = (\n");
    for m in &model.methods {
        let result = m
            .result
            .as_ref()
            .map_or_else(|| "None".to_owned(), |r| format!("{r:?}"));
        let _ = writeln!(
            out,
            "    {{\"name\": {:?}, \"direction\": {:?}, \"kind\": {:?}, \"params\": {:?}, \"result\": {result}}},",
            m.name, m.direction, m.kind, m.params
        );
    }
    out.push_str(
        ")\n\"\"\"The method table: name, direction, kind, params and result type.\"\"\"\n",
    );
    Ok(out)
}
