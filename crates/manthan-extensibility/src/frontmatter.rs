//! YAML front matter of Markdown files: `---`, YAML, `---`, then the body.

use serde::de::DeserializeOwned;

/// Splits `text` into its front matter (without the fences) and body. A file that does not
/// start with a `---` line has no front matter. A missing closing fence is an error.
pub fn split(text: &str) -> Result<(Option<&str>, &str), String> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let Some(rest) = text
        .strip_prefix("---\n")
        .or_else(|| text.strip_prefix("---\r\n"))
    else {
        return Ok((None, text));
    };
    let mut offset = 0;
    for line in rest.split_inclusive('\n') {
        if line.trim_end_matches(['\r', '\n']) == "---" {
            let yaml = &rest[..offset];
            let body = &rest[offset + line.len()..];
            return Ok((Some(yaml), body));
        }
        offset += line.len();
    }
    Err("front matter has no closing \"---\" line".to_owned())
}

/// Parses the front matter into `T` (an empty or absent block is `T`'s empty YAML document)
/// and returns it with the body.
pub fn parse<T: DeserializeOwned>(text: &str) -> Result<(T, &str), String> {
    let (yaml, body) = split(text)?;
    let yaml = yaml.filter(|y| !y.trim().is_empty()).unwrap_or("{}");
    let value = yaml_serde::from_str(yaml).map_err(|e| e.to_string())?;
    Ok((value, body))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_and_parses() {
        let (fm, body) = split("---\nname: x\n---\nhello\n").unwrap();
        assert_eq!((fm, body), (Some("name: x\n"), "hello\n"));
        assert_eq!(split("no front matter").unwrap(), (None, "no front matter"));
        assert!(split("---\nname: x\n").is_err());
        let (map, body): (std::collections::BTreeMap<String, String>, _) =
            parse("---\r\nname: x\r\n---\r\nbody").unwrap();
        assert_eq!(map["name"], "x");
        assert_eq!(body, "body");
    }
}
