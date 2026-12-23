//! Repo files → installable variants: quantization from the name, split shards, projectors.

use serde::Serialize;

/// Quantization names as they appear in GGUF file names, longest first so `Q4_K_M` wins over
/// `Q4_K`. These name formats, not models.
const QUANTS: &[&str] = &[
    "IQ2_XXS", "IQ3_XXS", "Q4_0_4_4", "Q4_0_4_8", "Q4_0_8_8", "IQ1_S", "IQ1_M", "IQ2_XS", "IQ2_S",
    "IQ2_M", "IQ3_XS", "IQ3_S", "IQ3_M", "IQ4_XS", "IQ4_NL", "Q2_K_S", "Q2_K_L", "Q2_K_XL",
    "Q3_K_S", "Q3_K_M", "Q3_K_L", "Q3_K_XL", "Q4_K_S", "Q4_K_M", "Q4_K_L", "Q4_K_XL", "Q5_K_S",
    "Q5_K_M", "Q5_K_L", "Q5_K_XL", "Q6_K_L", "Q6_K_XL", "Q8_K_XL", "MXFP4", "TQ1_0", "TQ2_0",
    "Q2_K", "Q3_K", "Q4_K", "Q5_K", "Q6_K", "Q4_0", "Q4_1", "Q5_0", "Q5_1", "Q8_0", "BF16", "F16",
    "F32",
];

/// The quantization in a file name, if any.
pub fn quantization(path: &str) -> Option<String> {
    let name = path.rsplit('/').next().unwrap_or(path).to_ascii_uppercase();
    let stem = name.strip_suffix(".GGUF").unwrap_or(&name);
    let boundary = |c: Option<char>| c.is_none_or(|c| !c.is_ascii_alphanumeric());
    let mut best: Option<(usize, &str)> = None;
    for q in QUANTS {
        for (at, _) in stem.match_indices(q) {
            let before = stem[..at].chars().next_back();
            let after = stem[at + q.len()..].chars().next();
            // `_` may follow (`Q4_K_M_L` is not a thing, but `Q8_0_` would be odd): letters may not.
            if boundary(before) && (boundary(after) || after == Some('_')) {
                let better = best.is_none_or(|(len, _)| q.len() > len);
                if better {
                    best = Some((q.len(), q));
                }
            }
        }
    }
    best.map(|(_, q)| (*q).to_owned())
}

/// `<stem>-00001-of-00003.gguf` → (`<stem>`, 1, 3).
pub fn shard(path: &str) -> Option<(&str, u32, u32)> {
    let base = path
        .strip_suffix(".gguf")
        .or_else(|| path.strip_suffix(".GGUF"))?;
    let (rest, count) = base.rsplit_once("-of-")?;
    let (stem, index) = rest.rsplit_once('-')?;
    let digits = |s: &str| s.len() == 5 && s.bytes().all(|b| b.is_ascii_digit());
    if !digits(index) || !digits(count) {
        return None;
    }
    let (index, count) = (index.parse().ok()?, count.parse().ok()?);
    (index >= 1 && index <= count).then_some((stem, index, count))
}

/// A vision projector, by name.
pub fn is_mmproj(path: &str) -> bool {
    path.rsplit('/')
        .next()
        .is_some_and(|n| n.to_ascii_lowercase().contains("mmproj"))
}

/// One GGUF file of a repo, with its LFS checksum.
#[allow(missing_docs)] // Fields as in api.md § Model catalog.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct RepoFile {
    pub path: String,
    pub size: u64,
    pub sha256: String,
}

/// One installable model: one file, or all shards of a split model.
#[allow(missing_docs)] // Fields as in api.md § Model catalog.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Variant {
    pub id: String,
    pub files: Vec<String>,
    pub quantization: Option<String>,
    pub size: u64,
    pub sha256: Vec<String>,
    pub shards: u32,
    pub memory_estimate_mb: u32,
    pub fits: bool,
    pub complete: bool,
}

/// A vision projector file.
#[allow(missing_docs)] // Fields as in api.md § Model catalog.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Projector {
    pub path: String,
    pub size: u64,
    pub sha256: String,
    pub quantization: Option<String>,
}

/// Groups model files into variants (sorted by id) and lists the projectors.
pub fn group(files: &[RepoFile], ctx_size: u32, budget_mb: u32) -> (Vec<Variant>, Vec<Projector>) {
    use std::collections::BTreeMap;
    type Shards<'a> = (u32, Vec<(u32, &'a RepoFile)>);
    let mut groups: BTreeMap<String, Shards<'_>> = BTreeMap::new();
    let mut projectors = Vec::new();
    for file in files {
        if is_mmproj(&file.path) {
            projectors.push(Projector {
                path: file.path.clone(),
                size: file.size,
                sha256: file.sha256.clone(),
                quantization: quantization(&file.path),
            });
            continue;
        }
        let (key, index, count) = match shard(&file.path) {
            Some((stem, index, count)) => (format!("{stem}\u{0}{count}"), index, count),
            None => (file.path.clone(), 1, 1),
        };
        let entry = groups.entry(key).or_insert((count, Vec::new()));
        if !entry.1.iter().any(|(i, _)| *i == index) {
            entry.1.push((index, file));
        }
    }
    let mut variants: Vec<Variant> = groups
        .into_values()
        .map(|(count, mut parts)| {
            parts.sort_by_key(|(i, _)| *i);
            let size = parts.iter().map(|(_, f)| f.size).sum();
            let estimate = manthan_flags::estimate_memory_mb(size, ctx_size);
            Variant {
                id: parts[0].1.path.clone(),
                files: parts.iter().map(|(_, f)| f.path.clone()).collect(),
                quantization: quantization(&parts[0].1.path),
                size,
                sha256: parts.iter().map(|(_, f)| f.sha256.clone()).collect(),
                shards: count,
                memory_estimate_mb: estimate,
                fits: estimate <= budget_mb,
                complete: u32::try_from(parts.len()).is_ok_and(|n| n == count)
                    && parts.first().is_some_and(|(i, _)| *i == 1),
            }
        })
        .collect();
    variants.sort_by(|a, b| a.id.cmp(&b.id));
    projectors.sort_by(|a, b| a.path.cmp(&b.path));
    (variants, projectors)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quantizations_are_parsed_from_names() {
        let q = |p: &str| quantization(p);
        assert_eq!(q("Qwen3-0.6B-Q8_0.gguf").as_deref(), Some("Q8_0"));
        assert_eq!(q("m-Q4_K_M.gguf").as_deref(), Some("Q4_K_M"));
        assert_eq!(q("m.Q4_K.gguf").as_deref(), Some("Q4_K"));
        assert_eq!(
            q("UD-Q4_K_XL/m-UD-Q4_K_XL-00001-of-00002.gguf").as_deref(),
            Some("Q4_K_XL")
        );
        assert_eq!(q("m-iq4_xs.gguf").as_deref(), Some("IQ4_XS"));
        assert_eq!(q("mmproj-model-f16.gguf").as_deref(), Some("F16"));
        assert_eq!(q("m-bf16.gguf").as_deref(), Some("BF16"));
        assert_eq!(q("plain.gguf"), None);
        assert_eq!(q("XQ8_0Y.gguf"), None);
    }

    #[test]
    fn split_shards_make_one_variant() {
        let f = |p: &str, size| RepoFile {
            path: p.to_owned(),
            size,
            sha256: "a".repeat(64),
        };
        let files = [
            f("big-Q4_K_M-00002-of-00002.gguf", 20),
            f("big-Q4_K_M-00001-of-00002.gguf", 10),
            f("half-Q8_0-00001-of-00003.gguf", 5),
            f("small-Q8_0.gguf", 1 << 30),
            f("mmproj-small-f16.gguf", 3),
        ];
        let (variants, projectors) = group(&files, 8192, 2048);
        let ids: Vec<_> = variants.iter().map(|v| v.id.as_str()).collect();
        assert_eq!(
            ids,
            [
                "big-Q4_K_M-00001-of-00002.gguf",
                "half-Q8_0-00001-of-00003.gguf",
                "small-Q8_0.gguf"
            ]
        );
        let big = &variants[0];
        assert_eq!((big.size, big.shards, big.complete), (30, 2, true));
        assert_eq!(big.files[1], "big-Q4_K_M-00002-of-00002.gguf");
        assert!(!variants[1].complete);
        assert!(!variants[2].fits && variants[0].fits);
        assert_eq!(projectors.len(), 1);
        assert_eq!(shard("a-00001-of-00002.gguf"), Some(("a", 1, 2)));
        assert_eq!(shard("a-00003-of-00002.gguf"), None);
        assert_eq!(shard("a-1-of-2.gguf"), None);
    }
}
