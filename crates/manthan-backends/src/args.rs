//! The deny-list for operator-supplied llama-server arguments and environment names
//! (`docs/specs/config.md` § Sidecar hardening, T-SIDE-03).
//!
//! Checked against `llama-server --help` of build 11146. Re-check it when the pinned build changes:
//! `tests/tiny_model.rs` fails if the installed binary has a flag that takes a path, URL, repository
//! or command and is not listed here.

/// Flags that Manthan owns or refuses, without the leading dashes. llama-server treats `_` in long
/// flags as `-`, and so does the check.
const RESERVED: &[&str] = &[
    // Owned by the manager.
    "host",
    "port",
    "m",
    "model",
    "a",
    "alias",
    "c",
    "ctx-size",
    "np",
    "parallel",
    "ngl",
    "gpu-layers",
    "n-gpu-layers",
    "mm",
    "mmproj",
    "mmproj-auto",
    "no-mmproj",
    "no-mmproj-auto",
    "metrics",
    "fit",
    "fitc",
    "fit-ctx",
    "fitt",
    "fit-target",
    "jinja",
    "no-jinja",
    "embedding",
    "embeddings",
    "rerank",
    "reranking",
    "pooling",
    "api-key",
    "api-key-file",
    "ui",
    "webui",
    "no-ui",
    "no-webui",
    "slots",
    "no-slots",
    "sleep-idle-seconds",
    "n",
    "predict",
    "n-predict",
    "ignore-eos",
    "tags",
    "sse-ping-interval",
    // Load other files, models or code.
    "hf",
    "hfr",
    "hf-repo",
    "hff",
    "hf-file",
    "hft",
    "hf-token",
    "dr",
    "docker-repo",
    "mu",
    "model-url",
    "mmu",
    "mmproj-url",
    "md",
    "model-draft",
    "spec-draft-model",
    "hfd",
    "hfrd",
    "hf-repo-draft",
    "spec-draft-hf",
    "spec-default",
    "lora",
    "lora-scaled",
    "lora-init-without-apply",
    "control-vector",
    "control-vector-scaled",
    "control-vector-layer-range",
    "chat-template",
    "chat-template-file",
    "grammar",
    "grammar-file",
    "j",
    "json-schema",
    "jf",
    "json-schema-file",
    "media-path",
    "models-dir",
    "models-preset",
    "models-max",
    "models-autoload",
    "no-models-autoload",
    "path",
    "slot-save-path",
    "lcs",
    "lookup-cache-static",
    "lcd",
    "lookup-cache-dynamic",
    "video-ffmpeg-dir",
    "ui-config",
    "webui-config",
    "ui-config-file",
    "webui-config-file",
    // Widen exposure or enable risky features.
    "tools",
    "tools-runtime",
    "ag",
    "agent",
    "no-ag",
    "no-agent",
    "mcp-servers-config",
    "mcp-servers-json",
    "ui-mcp-proxy",
    "webui-mcp-proxy",
    "no-ui-mcp-proxy",
    "no-webui-mcp-proxy",
    "props",
    "cors-origins",
    "cors-methods",
    "cors-headers",
    "cors-credentials",
    "no-cors-credentials",
    "api-prefix",
    "reuse-port",
    "ssl-key-file",
    "ssl-cert-file",
    // Logging: verbose logs hold prompts.
    "log-file",
    "log-prompts-dir",
    "v",
    "verbose",
    "log-verbose",
    "lv",
    "verbosity",
    "log-verbosity",
    // Print something and exit.
    "h",
    "help",
    "usage",
    "version",
    "cl",
    "cache-list",
    "completion-bash",
    "list-devices",
];

/// `--fim-qwen-7b-default`, `--gpt-oss-20b-default`, ...: presets that download a model and set
/// the port.
fn is_preset(name: &str) -> bool {
    name.ends_with("-default") || name.starts_with("fim-")
}

/// True if `arg` is a reserved flag, in its short, long or `--flag=value` form.
pub(crate) fn is_reserved(arg: &str) -> bool {
    let Some(rest) = arg.strip_prefix('-') else {
        return false;
    };
    let name = rest.trim_start_matches('-');
    let name = name.split_once('=').map_or(name, |(name, _)| name);
    let name = name.trim().replace('_', "-").to_ascii_lowercase();
    // `-C` (CPU mask) is not `-c` (context): only long flags compare without case.
    let short = !rest.starts_with('-') && !arg.contains('_');
    if short {
        let exact = rest.split_once('=').map_or(rest, |(name, _)| name).trim();
        return RESERVED.contains(&exact) || (exact.len() > 3 && RESERVED.contains(&&*name));
    }
    RESERVED.contains(&&*name) || is_preset(&name)
}

/// Rejects reserved llama-server flags (short, long and `--flag=value` forms), returning the
/// offending arguments. Values after a flag are only refused if they look like a reserved flag.
pub fn validate_extra_args(args: &[String]) -> Result<(), Vec<String>> {
    refuse(args, |arg| is_reserved(arg) || arg.contains('\0'))
}

/// Rejects `LLAMA_*` and `MANTHAN_*` names, returning the offending ones. Also refuses names that
/// are no variable names, and loader variables that inject code into the child.
pub fn validate_env_passthrough(names: &[String]) -> Result<(), Vec<String>> {
    refuse(names, |name| {
        let upper = name.to_ascii_uppercase();
        let valid = !name.is_empty()
            && !name.starts_with(|c: char| c.is_ascii_digit())
            && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
        let reserved = ["LLAMA_", "MANTHAN_", "DYLD_", "LD_"];
        !valid || reserved.iter().any(|prefix| upper.starts_with(prefix))
    })
}

fn refuse(items: &[String], bad: impl Fn(&str) -> bool) -> Result<(), Vec<String>> {
    let refused: Vec<String> = items.iter().filter(|i| bad(i)).cloned().collect();
    if refused.is_empty() {
        Ok(())
    } else {
        Err(refused)
    }
}

/// whisper-server options an operator may add, with whether each takes a value. An allow-list,
/// because whisper-server can also load models, serve a folder and write files (`--public`,
/// `--dtw`, `--tmp-dir`, `--vad-model`, ...).
const WHISPER_ALLOWED: &[(&str, &str, bool)] = &[
    ("-p", "--processors", true),
    ("-bo", "--best-of", true),
    ("-bs", "--beam-size", true),
    ("-ac", "--audio-ctx", true),
    ("-wt", "--word-thold", true),
    ("-et", "--entropy-thold", true),
    ("-lpt", "--logprob-thold", true),
    ("-nf", "--no-fallback", false),
    ("-sns", "--suppress-nst", false),
    ("-nth", "--no-speech-thold", true),
    ("-fa", "--flash-attn", false),
    ("-nfa", "--no-flash-attn", false),
    ("-ng", "--no-gpu", false),
    ("-dev", "--device", true),
    ("-mc", "--max-context", true),
    ("-ml", "--max-len", true),
    ("-sow", "--split-on-word", false),
];

/// Accepts only the options of [`WHISPER_ALLOWED`], each followed by a number where it takes a
/// value. Returns the offending arguments.
pub fn validate_whisper_args(args: &[String]) -> Result<(), Vec<String>> {
    let mut refused = Vec::new();
    let mut items = args.iter();
    while let Some(arg) = items.next() {
        let known = WHISPER_ALLOWED
            .iter()
            .find(|(short, long, _)| arg == short || arg == long);
        match known {
            Some((.., true)) => match items.next() {
                Some(value) if value.parse::<f64>().is_ok_and(f64::is_finite) => {}
                Some(value) => refused.extend([arg.clone(), value.clone()]),
                None => refused.push(arg.clone()),
            },
            Some((.., false)) => {}
            None => refused.push(arg.clone()),
        }
    }
    if refused.is_empty() {
        Ok(())
    } else {
        Err(refused)
    }
}

/// Flags of vLLM and SGLang that Manthan sets itself, or that would expose the engine, load code
/// or move its key: refused in `extra_args`. Both engines accept `_` for `-` in long flags.
const GPU_RESERVED: &[&str] = &[
    "host",
    "port",
    "api-key",
    "config",
    "served-model-name",
    "model",
    "model-path",
    "tokenizer",
    "tokenizer-path",
    "max-model-len",
    "context-length",
    "max-num-seqs",
    "max-running-requests",
    "lora-modules",
    "lora-paths",
    "enable-lora",
    "trust-remote-code",
    "allowed-local-media-path",
    "allowed-origins",
    "root-path",
    "ssl-keyfile",
    "ssl-certfile",
    "uds",
    "chat-template",
    "middleware",
    "response-role",
    "enable-auto-tool-choice",
    "tool-call-parser",
    "tool-parser-plugin",
    "admin-api-key",
];

/// Checks `extra_args` of a vLLM or SGLang sidecar against the deny-list.
///
/// # Errors
/// The refused arguments.
pub fn validate_gpu_args(args: &[String]) -> Result<(), Vec<String>> {
    let refused: Vec<String> = args
        .iter()
        .filter(|arg| {
            let Some(flag) = arg.strip_prefix("--") else {
                return false;
            };
            let name = flag.split('=').next().unwrap_or(flag).replace('_', "-");
            GPU_RESERVED.contains(&name.as_str())
        })
        .cloned()
        .collect();
    if refused.is_empty() {
        Ok(())
    } else {
        Err(refused)
    }
}

#[cfg(test)]
mod gpu_tests {
    use super::validate_gpu_args;

    #[test]
    fn gpu_engine_args_keep_their_owned_flags() {
        let ok: Vec<String> = [
            "--gpu-memory-utilization",
            "0.85",
            "--dtype=half",
            "--enforce-eager",
        ]
        .map(str::to_owned)
        .to_vec();
        assert_eq!(validate_gpu_args(&ok), Ok(()));
        let bad: Vec<String> = [
            "--api_key=x",
            "--port",
            "1",
            "--trust-remote-code",
            "--host=0.0.0.0",
        ]
        .map(str::to_owned)
        .to_vec();
        assert_eq!(
            validate_gpu_args(&bad),
            Err([
                "--api_key=x",
                "--port",
                "--trust-remote-code",
                "--host=0.0.0.0"
            ]
            .map(str::to_owned)
            .to_vec())
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whisper_args_are_an_allow_list() {
        let ok = strings(&["-bs", "5", "--no-fallback", "-et", "2.4", "-lpt", "-1.0"]);
        assert_eq!(validate_whisper_args(&ok), Ok(()));
        for bad in [
            &["--public", "/"][..],
            &["--dtw", "x"],
            &["-m", "other.bin"],
            &["--tmp-dir", "/tmp"],
            &["-bs"],
            &["-bs", "five"],
            &["--host", "0.0.0.0"],
        ] {
            assert!(validate_whisper_args(&strings(bad)).is_err(), "{bad:?}");
        }
    }

    fn strings(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn sidecar_args_reject_reserved_flags() {
        for name in RESERVED {
            let dashes = if name.len() <= 4 { "-" } else { "--" };
            let flag = format!("{dashes}{name}");
            for form in [
                vec![flag.clone()],
                vec![flag.clone(), "x".to_owned()],
                vec![format!("{flag}=x")],
                vec![format!("--{name}")],
                vec![format!("--{name}=x")],
            ] {
                let refused = validate_extra_args(&form).unwrap_err();
                assert_eq!(refused, vec![form[0].clone()], "{form:?}");
            }
        }
        // Every flag config.md lists, as written there.
        for flag in [
            "--host",
            "--port",
            "-m",
            "--model",
            "-a",
            "--alias",
            "-c",
            "--ctx-size",
            "-np",
            "--parallel",
            "-ngl",
            "--gpu-layers",
            "--n-gpu-layers",
            "--mmproj",
            "-mm",
            "--metrics",
            "-fit",
            "--fit",
            "-fitc",
            "--fit-ctx",
            "--jinja",
            "--no-jinja",
            "--embedding",
            "--embeddings",
            "--pooling",
            "--api-key",
            "--api-key-file",
            "--webui",
            "--no-webui",
            "-hf",
            "--hf-repo",
            "-hff",
            "--hf-file",
            "--hf-token",
            "-mu",
            "--model-url",
            "-md",
            "--model-draft",
            "--spec-draft-model",
            "-hfd",
            "-hfrd",
            "--hf-repo-draft",
            "--spec-draft-hf",
            "--lora",
            "--lora-scaled",
            "--control-vector",
            "--control-vector-scaled",
            "--control-vector-layer-range",
            "--chat-template",
            "--chat-template-file",
            "--grammar-file",
            "--media-path",
            "--models-dir",
            "--models-preset",
            "--path",
            "--slot-save-path",
            "--tools",
            "--tools-runtime",
            "--props",
            "--cors-origins",
            "--cors-methods",
            "--cors-headers",
            "--cors-credentials",
            "--no-cors-credentials",
            "--api-prefix",
            "--reuse-port",
            "--ssl-key-file",
            "--ssl-cert-file",
            "--log-file",
            "-v",
            "--verbose",
            "-lv",
            "--log-verbosity",
        ] {
            assert!(is_reserved(flag), "{flag}");
        }
        // llama-server reads `--api_key` as `--api-key`.
        for arg in [
            "--api_key",
            "--ctx_size=1",
            "--HOST",
            "--gpt-oss-20b-default",
        ] {
            assert!(is_reserved(arg), "{arg}");
        }
    }

    #[test]
    fn harmless_arguments_pass() {
        let ok = [
            "--threads",
            "4",
            "-C",
            "0xff",
            "--flash-attn",
            "on",
            "-ub",
            "512",
            "--temp=-1",
        ];
        assert_eq!(validate_extra_args(&strings(&ok)), Ok(()));
        let mixed = strings(&["--threads", "4", "--host=0.0.0.0", "-v"]);
        let refused = validate_extra_args(&mixed).unwrap_err();
        assert_eq!(refused, strings(&["--host=0.0.0.0", "-v"]));
    }

    #[test]
    fn env_passthrough_rejects_reserved_names() {
        assert_eq!(
            validate_env_passthrough(&strings(&["CUDA_VISIBLE_DEVICES"])),
            Ok(())
        );
        for name in [
            "LLAMA_ARG_HOST",
            "llama_api_key",
            "MANTHAN_AUTH__JWT__KEY_FILE",
            "LD_PRELOAD",
            "DYLD_INSERT_LIBRARIES",
            "",
            "A=B",
            "A B",
            "1A",
        ] {
            assert!(
                validate_env_passthrough(&strings(&[name])).is_err(),
                "{name}"
            );
        }
    }
}
