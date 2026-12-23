//! The GGUF header: magic, version and `general.architecture` (to say what an Ollama blob is).

use std::io::Read;

/// The first four bytes of every GGUF file.
pub const MAGIC: &[u8; 4] = b"GGUF";

/// What the header says.
#[allow(missing_docs)] // Fields as in api.md § Model catalog.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Header {
    pub version: u32,
    pub architecture: Option<String>,
}

/// Versions llama.cpp reads.
pub fn supported_version(version: u32) -> bool {
    matches!(version, 2 | 3)
}

/// `None` when the bytes are not GGUF. Reads at most the first 64 metadata pairs, and gives up
/// (keeping the version) on anything odd.
pub fn read_header(reader: &mut impl Read) -> Option<Header> {
    let mut magic = [0; 4];
    reader.read_exact(&mut magic).ok()?;
    if &magic != MAGIC {
        return None;
    }
    let version = u32::from_le_bytes(read_n(reader)?);
    let mut header = Header {
        version,
        architecture: None,
    };
    if !supported_version(version) {
        return Some(header);
    }
    let _tensors = u64::from_le_bytes(read_n(reader)?);
    let pairs = u64::from_le_bytes(read_n(reader)?);
    for _ in 0..pairs.min(64) {
        let Some(key) = read_string(reader) else {
            break;
        };
        let Some(kind) = read_n::<4>(reader).map(u32::from_le_bytes) else {
            break;
        };
        if key == "general.architecture" && kind == 8 {
            header.architecture = read_string(reader);
            break;
        }
        if skip_value(reader, kind, 0).is_none() {
            break;
        }
    }
    Some(header)
}

fn read_n<const N: usize>(reader: &mut impl Read) -> Option<[u8; N]> {
    let mut buf = [0; N];
    reader.read_exact(&mut buf).ok()?;
    Some(buf)
}

fn read_string(reader: &mut impl Read) -> Option<String> {
    let len = u64::from_le_bytes(read_n(reader)?);
    if len > 1 << 16 {
        return None;
    }
    let mut buf = vec![0; usize::try_from(len).ok()?];
    reader.read_exact(&mut buf).ok()?;
    String::from_utf8(buf).ok()
}

fn skip(reader: &mut impl Read, bytes: u64) -> Option<()> {
    let copied = std::io::copy(&mut reader.take(bytes), &mut std::io::sink()).ok()?;
    (copied == bytes).then_some(())
}

/// GGUF value types: 0–7 and 10–12 are fixed-size numbers, 8 a string, 9 an array.
fn skip_value(reader: &mut impl Read, kind: u32, depth: u32) -> Option<()> {
    let fixed = match kind {
        0 | 1 | 7 => 1,
        2 | 3 => 2,
        4..=6 => 4,
        10..=12 => 8,
        8 => {
            let len = u64::from_le_bytes(read_n(reader)?);
            return skip(reader, len);
        }
        9 if depth == 0 => {
            let inner = u32::from_le_bytes(read_n(reader)?);
            let count = u64::from_le_bytes(read_n(reader)?);
            if count > 1 << 24 {
                return None;
            }
            for _ in 0..count {
                skip_value(reader, inner, depth + 1)?;
            }
            return Some(());
        }
        _ => return None,
    };
    skip(reader, fixed)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A minimal GGUF v3 header with one array pair and the architecture.
    pub fn header_bytes(arch: &str) -> Vec<u8> {
        let mut out = MAGIC.to_vec();
        out.extend(3u32.to_le_bytes());
        out.extend(0u64.to_le_bytes());
        out.extend(2u64.to_le_bytes());
        let string = |out: &mut Vec<u8>, s: &str| {
            out.extend((s.len() as u64).to_le_bytes());
            out.extend(s.as_bytes());
        };
        string(&mut out, "tokenizer.ggml.tokens");
        out.extend(9u32.to_le_bytes());
        out.extend(8u32.to_le_bytes());
        out.extend(2u64.to_le_bytes());
        string(&mut out, "a");
        string(&mut out, "bc");
        string(&mut out, "general.architecture");
        out.extend(8u32.to_le_bytes());
        string(&mut out, arch);
        out
    }

    #[test]
    fn headers_are_read() {
        let bytes = header_bytes("qwen3");
        let h = read_header(&mut bytes.as_slice()).unwrap();
        assert_eq!((h.version, h.architecture.as_deref()), (3, Some("qwen3")));
        assert_eq!(read_header(&mut &b"NOPE...."[..]), None);
        let mut old = MAGIC.to_vec();
        old.extend(1u32.to_le_bytes());
        assert_eq!(read_header(&mut old.as_slice()).unwrap().version, 1);
        // Truncated after the counts: version known, no architecture.
        let cut = &bytes[..30];
        assert_eq!(read_header(&mut &cut[..]).unwrap().architecture, None);
    }
}
