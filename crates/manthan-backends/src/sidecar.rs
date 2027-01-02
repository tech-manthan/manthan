use std::path::PathBuf;
use std::process::Stdio;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use manthan_config::{GpuLayers, GpuLayersNamed, ModelEngine, Pooling, Secret, ToolCallFormat};
use manthan_db::ModelRow;
use manthan_protocol::manthan::admin::BackendKind;

use crate::args::{
    validate_env_passthrough, validate_extra_args, validate_gpu_args, validate_whisper_args,
};

/// Variables the child gets when they are set here. The Windows ones: the profile and temp
/// directories, and `SystemRoot`, without which Winsock and the GPU runtimes fail to load.
#[cfg(not(windows))]
const INHERITED_ENV: &[&str] = &["HOME", "TMPDIR", "LANG", "LC_ALL"];
#[cfg(windows)]
const INHERITED_ENV: &[&str] = &[
    "USERPROFILE",
    "LOCALAPPDATA",
    "TEMP",
    "TMP",
    "SystemRoot",
    "SystemDrive",
    "WINDIR",
];

/// Which program a sidecar runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Engine {
    /// llama.cpp's `llama-server`: chat, completions, embeddings, rerank.
    LlamaServer,
    /// whisper.cpp's `whisper-server`: models with the `transcription` capability.
    Whisper,
    /// `vllm serve`: `openai_compat` models with `engine = "vllm"` and a `path`.
    Vllm,
    /// `python3 -m sglang.launch_server`: `engine = "sglang"` and a `path`.
    Sglang,
}

impl Engine {
    /// The engine of a local model.
    #[must_use]
    pub fn of(model: &ModelRow) -> Self {
        if model.backend == BackendKind::OpenaiCompat {
            match model.settings.engine {
                Some(ModelEngine::Sglang) => return Self::Sglang,
                Some(ModelEngine::Vllm) => return Self::Vllm,
                _ => {}
            }
        }
        if model.capabilities.iter().any(|c| c == "transcription") {
            Self::Whisper
        } else {
            Self::LlamaServer
        }
    }

    /// For messages.
    #[must_use]
    pub const fn program(self) -> &'static str {
        match self {
            Self::LlamaServer => "llama-server",
            Self::Whisper => "whisper-server",
            Self::Vllm => "vllm",
            Self::Sglang => "sglang",
        }
    }

    /// vLLM or SGLang: an OpenAI-compatible server under `/v1`.
    #[must_use]
    pub const fn is_gpu(self) -> bool {
        matches!(self, Self::Vllm | Self::Sglang)
    }
}

/// Everything needed to spawn one sidecar, as in `docs/specs/config.md` § Sidecar hardening and
/// § Whisper sidecar.
#[derive(Clone, Debug)]
pub struct SidecarSpec {
    /// The program.
    pub engine: Engine,
    /// The model to serve.
    pub model: ModelRow,
    /// Absolute, resolved before the spawn: `PATH` is not passed to the child.
    pub binary: PathBuf,
    /// Port on 127.0.0.1.
    pub port: u16,
    /// 32 fresh random bytes per spawn. Passed only in the environment variable `LLAMA_API_KEY`,
    /// never on argv or in a file. whisper-server has no key, so it does not get one.
    pub api_key: Secret<String>,
    /// The fixed arguments, then the validated `extra_args`.
    pub args: Vec<String>,
    /// The complete child environment, applied after `env_clear()`.
    pub env: Vec<(String, Secret<String>)>,
    /// Files written (private, new) before the spawn: SGLang reads its key from a config file,
    /// since it has no environment variable for it.
    pub files: Vec<(PathBuf, Secret<String>)>,
}

/// The inputs of [`SidecarSpec::build`] that do not come from the model row.
#[derive(Clone, Debug)]
pub struct SidecarLaunch {
    /// Absolute path of llama-server.
    pub binary: PathBuf,
    /// Port on 127.0.0.1.
    pub port: u16,
    /// The model file, resolved by [`crate::resolve_model_path`].
    pub model_file: PathBuf,
    /// The vision projector, resolved the same way.
    pub mmproj_file: Option<PathBuf>,
    /// `backends.llama_server.extra_args`.
    pub extra_args: Vec<String>,
    /// `backends.llama_server.env_passthrough`.
    pub env_passthrough: Vec<String>,
    /// whisper-server only: a private directory for its (empty) public folder and temporary
    /// files.
    pub work_dir: PathBuf,
    /// whisper-server only: `--threads`, 0 = its default.
    pub threads: u32,
    /// whisper-server only: the resolved ffmpeg when `backends.whisper.convert` is on.
    pub ffmpeg: Option<PathBuf>,
    /// vLLM and SGLang: arguments before the server's own (`serve`, `-m sglang.launch_server`).
    pub launcher_args: Vec<String>,
}

/// Why a model cannot be launched as configured.
#[derive(thiserror::Error, Clone, Debug, PartialEq, Eq)]
pub enum SidecarSpecError {
    /// Reserved flags in `extra_args`.
    #[error("extra_args contains reserved llama-server flags: {}", .0.join(", "))]
    ReservedArgs(Vec<String>),
    /// Reserved names in `env_passthrough`.
    #[error("env_passthrough contains reserved names: {}", .0.join(", "))]
    ReservedEnv(Vec<String>),
    /// The model row contradicts itself.
    #[error("{0}")]
    InvalidModel(&'static str),
}

impl SidecarSpec {
    /// Builds the launch contract with a fresh API key. `env` reads the parent environment.
    pub fn build(
        model: &ModelRow,
        launch: SidecarLaunch,
        env: impl Fn(&str) -> Option<String>,
    ) -> Result<Self, SidecarSpecError> {
        let engine = Engine::of(model);
        let check = match engine {
            Engine::LlamaServer => validate_extra_args,
            Engine::Whisper => validate_whisper_args,
            Engine::Vllm | Engine::Sglang => validate_gpu_args,
        };
        check(&launch.extra_args).map_err(SidecarSpecError::ReservedArgs)?;
        check(&model.settings.extra_args).map_err(SidecarSpecError::ReservedArgs)?;
        validate_env_passthrough(&launch.env_passthrough).map_err(SidecarSpecError::ReservedEnv)?;
        let api_key = Secret::new(URL_SAFE_NO_PAD.encode(rand::random::<[u8; 32]>()));
        let mut files = Vec::new();
        let mut args = match engine {
            Engine::LlamaServer => fixed_args(model, &launch)?,
            Engine::Whisper => whisper_args(model, &launch)?,
            Engine::Vllm | Engine::Sglang => gpu_args(engine, model, &launch)?,
        };
        if engine == Engine::Sglang {
            let file = launch.work_dir.join("sglang-key.yaml");
            args.extend(["--config".to_owned(), utf8(&file)?]);
            let yaml = format!("api-key: \"{}\"\n", api_key.expose());
            files.push((file, Secret::new(yaml)));
        }
        args.extend(launch.extra_args);
        args.extend(model.settings.extra_args.iter().cloned());

        let inherited = INHERITED_ENV.iter().map(|name| (*name).to_owned());
        let names = inherited.chain(launch.env_passthrough);
        let mut env: Vec<_> = names
            .filter_map(|name| env(&name).map(|value| (name, Secret::new(value))))
            .collect();
        match engine {
            Engine::LlamaServer => env.push(("LLAMA_API_KEY".to_owned(), api_key.clone())),
            Engine::Vllm => env.push(("VLLM_API_KEY".to_owned(), api_key.clone())),
            Engine::Sglang => {}
            Engine::Whisper => {
                // `--convert` runs `ffmpeg` by name: only its own directory is searched.
                let dir = launch.ffmpeg.as_deref().and_then(std::path::Path::parent);
                if let Some(dir) = dir.and_then(std::path::Path::to_str) {
                    env.push(("PATH".to_owned(), Secret::new(dir.to_owned())));
                }
            }
        }
        Ok(Self {
            engine,
            model: model.clone(),
            binary: launch.binary,
            port: launch.port,
            api_key,
            args,
            env,
            files,
        })
    }

    /// The only way to build the child process. It is killed when its handle is dropped, has its
    /// own process group (so Ctrl-C reaches Manthan, which drains first), and its output is piped
    /// to the manager, which filters it into the sidecar log.
    pub fn command(&self) -> tokio::process::Command {
        let mut command = tokio::process::Command::new(&self.binary);
        command
            .args(&self.args)
            .env_clear()
            .envs(self.env.iter().map(|(name, value)| (name, value.expose())))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        manthan_os::process::isolate(&mut command);
        command
    }
}

fn utf8(p: &std::path::Path) -> Result<String, SidecarSpecError> {
    p.to_str()
        .map(str::to_owned)
        .ok_or(SidecarSpecError::InvalidModel("model path is not UTF-8"))
}

/// The fixed whisper-server arguments (`docs/specs/config.md` § Whisper sidecar).
fn whisper_args(model: &ModelRow, launch: &SidecarLaunch) -> Result<Vec<String>, SidecarSpecError> {
    if model.capabilities.len() != 1 {
        return Err(SidecarSpecError::InvalidModel(
            "transcription cannot be combined with another capability",
        ));
    }
    let public = launch.work_dir.join("public");
    let mut args: Vec<String> = [
        "--host",
        "127.0.0.1",
        "--port",
        &launch.port.to_string(),
        "-m",
        &utf8(&launch.model_file)?,
        "-l",
        "auto",
        "--inference-path",
        "/v1/audio/transcriptions",
        "--public",
        &utf8(&public)?,
    ]
    .map(str::to_owned)
    .to_vec();
    if launch.threads > 0 {
        args.extend(["--threads".to_owned(), launch.threads.to_string()]);
    }
    if launch.ffmpeg.is_some() {
        let tmp = launch.work_dir.join("tmp");
        args.extend(["--convert".to_owned(), "--tmp-dir".to_owned(), utf8(&tmp)?]);
    }
    Ok(args)
}

/// The tokens llama-server's KV cache holds so that each of `slots` requests can use the whole
/// per-request window `ctx_size`.
fn kv_cache_tokens(ctx_size: u32, slots: u32) -> u32 {
    ctx_size.saturating_mul(slots.max(1))
}

/// vLLM and SGLang: loopback, the served name, the context and concurrency of the row, the LoRA
/// adapters as their own names, and the tool parser when the row says which format it writes.
fn gpu_args(
    engine: Engine,
    model: &ModelRow,
    launch: &SidecarLaunch,
) -> Result<Vec<String>, SidecarSpecError> {
    let settings = &model.settings;
    let path = utf8(&launch.model_file)?;
    let port = launch.port.to_string();
    let (ctx, seqs) = (
        model.ctx_size.to_string(),
        settings.parallel.max(1).to_string(),
    );
    let mut args = launch.launcher_args.clone();
    let owned: [&str; 8] = match engine {
        Engine::Vllm => [
            &path,
            "--host",
            "127.0.0.1",
            "--port",
            &port,
            "--served-model-name",
            &model.name,
            "--max-model-len",
        ],
        _ => [
            "--model-path",
            &path,
            "--host",
            "127.0.0.1",
            "--port",
            &port,
            "--served-model-name",
            &model.name,
        ],
    };
    args.extend(owned.map(str::to_owned));
    match engine {
        Engine::Vllm => args.extend([ctx, "--max-num-seqs".to_owned(), seqs]),
        _ => args.extend([
            "--context-length".to_owned(),
            ctx,
            "--max-running-requests".to_owned(),
            seqs,
        ]),
    }
    if !settings.lora_adapters.is_empty() {
        // Adapters live under `models_dir/<base path>.lora/<adapter name>`.
        let dir = launch.model_file.with_extension("lora");
        let pairs = settings
            .lora_adapters
            .iter()
            .map(|name| Ok(format!("{name}={}", utf8(&dir.join(name))?)))
            .collect::<Result<Vec<_>, SidecarSpecError>>()?;
        match engine {
            Engine::Vllm => args.extend(["--enable-lora".to_owned(), "--lora-modules".to_owned()]),
            _ => args.push("--lora-paths".to_owned()),
        }
        args.extend(pairs);
    }
    let parser = match settings.tool_call_format {
        Some(ToolCallFormat::Hermes | ToolCallFormat::Qwen) => Some("hermes"),
        Some(ToolCallFormat::Llama3) => Some(if engine == Engine::Vllm {
            "llama3_json"
        } else {
            "llama3"
        }),
        Some(ToolCallFormat::Mistral) => Some("mistral"),
        Some(ToolCallFormat::Auto) | None => None,
    };
    if let Some(parser) = parser {
        if engine == Engine::Vllm {
            args.push("--enable-auto-tool-choice".to_owned());
        }
        args.extend(["--tool-call-parser".to_owned(), parser.to_owned()]);
    }
    if engine == Engine::Sglang {
        args.push("--enable-metrics".to_owned());
    }
    Ok(args)
}

fn fixed_args(model: &ModelRow, launch: &SidecarLaunch) -> Result<Vec<String>, SidecarSpecError> {
    let has = |name: &str| model.capabilities.iter().any(|c| c == name);
    let settings = &model.settings;
    let embeds = has("embeddings");
    if embeds && (has("chat") || has("completions")) {
        return Err(SidecarSpecError::InvalidModel(
            "embeddings cannot be combined with chat or completions",
        ));
    }
    let path = |p: &std::path::Path| {
        p.to_str()
            .map(str::to_owned)
            .ok_or(SidecarSpecError::InvalidModel("model path is not UTF-8"))
    };
    let gpu_layers = match settings.gpu_layers {
        GpuLayers::Count(n) => n.to_string(),
        GpuLayers::Named(GpuLayersNamed::Auto) => "auto".to_owned(),
        GpuLayers::Named(GpuLayersNamed::All) => "all".to_owned(),
    };
    let mut args: Vec<String> = Vec::new();
    let mut add = |items: &[&str]| args.extend(items.iter().map(|s| (*s).to_owned()));
    add(&["--host", "127.0.0.1", "--port", &launch.port.to_string()]);
    add(&["-m", &path(&launch.model_file)?, "--alias", &model.name]);
    add(&["--no-webui", "--metrics", "--fit", "off"]);
    // llama-server splits `--ctx-size` evenly over the slots, and `ctx_size` is the window of one
    // request, so the whole cache is `ctx_size × parallel`.
    let slots = settings.parallel.max(1);
    add(&[
        "--ctx-size",
        &kv_cache_tokens(model.ctx_size, slots).to_string(),
    ]);
    add(&["--parallel", &slots.to_string()]);
    add(&["--n-gpu-layers", &gpu_layers]);
    if has("rerank") {
        if model.capabilities.len() != 1 {
            return Err(SidecarSpecError::InvalidModel(
                "rerank cannot be combined with another capability",
            ));
        }
        if !matches!(settings.pooling, None | Some(Pooling::Rank)) {
            return Err(SidecarSpecError::InvalidModel(
                "a rerank model takes only rank pooling",
            ));
        }
        add(&["--reranking"]);
        return Ok(args);
    }
    if embeds {
        let pooling = match settings.pooling {
            Some(Pooling::None) => "none",
            Some(Pooling::Mean) => "mean",
            Some(Pooling::Cls) => "cls",
            Some(Pooling::Last) => "last",
            Some(Pooling::Rank) => "rank",
            None => {
                return Err(SidecarSpecError::InvalidModel(
                    "embedding models need pooling",
                ));
            }
        };
        add(&["--embedding", "--pooling", pooling]);
        return Ok(args);
    }
    if settings.pooling.is_some() {
        return Err(SidecarSpecError::InvalidModel(
            "pooling is only for embedding models",
        ));
    }
    add(&[if settings.jinja {
        "--jinja"
    } else {
        "--no-jinja"
    }]);
    if let Some(mmproj) = &launch.mmproj_file {
        add(&["--mmproj", &path(mmproj)?]);
    }
    for (flag, value) in [
        ("--cache-type-k", &settings.cache_type_k),
        ("--cache-type-v", &settings.cache_type_v),
    ] {
        let Some(value) = value else { continue };
        let word = |c: char| c.is_ascii_alphanumeric() || c == '_';
        if value.is_empty() || !value.chars().all(word) {
            return Err(SidecarSpecError::InvalidModel("invalid KV cache type"));
        }
        add(&[flag, value]);
    }
    Ok(args)
}

#[cfg(test)]
mod tests {
    use manthan_db::{ModelSettings, ModelSource};
    use manthan_protocol::manthan::admin::LoadMode;
    use manthan_protocol::time::UnixMillis;
    use pretty_assertions::assert_eq;

    use super::*;

    fn row() -> ModelRow {
        ModelRow {
            id: uuid::Uuid::now_v7(),
            name: "m".into(),
            display_name: "m".into(),
            source: ModelSource::Config,
            backend: BackendKind::LlamaServer,
            capabilities: vec!["chat".into()],
            path: Some("m.gguf".into()),
            sha256: None,
            mmproj_path: None,
            mmproj_sha256: None,
            url: None,
            settings: ModelSettings::default(),
            ctx_size: 8192,
            max_context: 4096,
            max_output_tokens: 1024,
            load_mode: LoadMode::OnDemand,
            idle_unload_ms: 0,
            memory_estimate_mb: 100,
            allowed_plans: vec!["*".into()],
            enabled: true,
            owned_by: "manthan".into(),
            created_at: UnixMillis(0),
            updated_at: UnixMillis(0),
            deleted_at: None,
        }
    }

    fn launch() -> SidecarLaunch {
        SidecarLaunch {
            binary: "/usr/bin/env".into(),
            port: 4242,
            model_file: "/models/m.gguf".into(),
            mmproj_file: None,
            extra_args: vec![],
            env_passthrough: vec![],
            work_dir: "/data/sidecars/m".into(),
            threads: 0,
            ffmpeg: None,
            launcher_args: vec![],
        }
    }

    #[test]
    fn vllm_and_sglang_get_loopback_their_key_and_adapters() {
        let mut model = row();
        model.backend = BackendKind::OpenaiCompat;
        model.settings.engine = Some(ModelEngine::Vllm);
        model.settings.lora_adapters = vec!["sql".into()];
        model.settings.tool_call_format = Some(ToolCallFormat::Hermes);
        let mut with = launch();
        with.model_file = "/models/qwen".into();
        with.launcher_args = vec!["serve".into()];
        let spec = build(&model, with.clone()).unwrap();
        assert_eq!(spec.engine, Engine::Vllm);
        // Paths the launcher joins get the platform's separator.
        let sep = std::path::MAIN_SEPARATOR;
        let expected = format!(
            "serve /models/qwen --host 127.0.0.1 --port 4242 --served-model-name m \
             --max-model-len 8192 --max-num-seqs 2 --enable-lora --lora-modules \
             sql=/models/qwen.lora{sep}sql --enable-auto-tool-choice --tool-call-parser hermes"
        );
        assert_eq!(spec.args.join(" "), expected);
        let key = spec.env.iter().find(|(n, _)| n == "VLLM_API_KEY").unwrap();
        assert_eq!(key.1.expose(), spec.api_key.expose());
        assert!(!spec.args.join(" ").contains(spec.api_key.expose().as_str()));

        model.settings.engine = Some(ModelEngine::Sglang);
        let spec = build(&model, with.clone()).unwrap();
        assert_eq!(spec.engine, Engine::Sglang);
        let args = spec.args.join(" ");
        assert!(
            args.starts_with("serve --model-path /models/qwen --host 127.0.0.1"),
            "{args}"
        );
        assert!(
            args.contains(&format!("--lora-paths sql=/models/qwen.lora{sep}sql")),
            "{args}"
        );
        assert!(
            args.contains(&format!("--config /data/sidecars/m{sep}sglang-key.yaml")),
            "{args}"
        );
        assert!(!args.contains(spec.api_key.expose().as_str()));
        assert!(
            spec.files[0]
                .1
                .expose()
                .contains(spec.api_key.expose().as_str())
        );

        with.extra_args = vec!["--host=0.0.0.0".into()];
        assert!(matches!(
            build(&model, with),
            Err(SidecarSpecError::ReservedArgs(_))
        ));
    }

    #[test]
    fn rerank_and_whisper_models_get_their_own_arguments() {
        let mut model = row();
        model.capabilities = vec!["rerank".into()];
        let spec = build(&model, launch()).unwrap();
        assert_eq!(spec.engine, Engine::LlamaServer);
        assert!(
            spec.args
                .join(" ")
                .ends_with("--n-gpu-layers all --reranking")
        );
        model.settings.pooling = Some(Pooling::Last);
        assert!(build(&model, launch()).is_err());

        let mut whisper = row();
        whisper.capabilities = vec!["transcription".into()];
        let mut with = launch();
        with.threads = 3;
        with.ffmpeg = Some("/opt/bin/ffmpeg".into());
        with.extra_args = vec!["-bs".into(), "5".into()];
        let spec = build(&whisper, with).unwrap();
        assert_eq!(spec.engine, Engine::Whisper);
        let sep = std::path::MAIN_SEPARATOR;
        let expected = format!(
            "--host 127.0.0.1 --port 4242 -m /models/m.gguf -l auto \
             --inference-path /v1/audio/transcriptions --public /data/sidecars/m{sep}public \
             --threads 3 --convert --tmp-dir /data/sidecars/m{sep}tmp -bs 5"
        );
        assert_eq!(spec.args.join(" "), expected);
        assert!(!spec.env.iter().any(|(name, _)| name == "LLAMA_API_KEY"));
        let path = spec.env.iter().find(|(name, _)| name == "PATH");
        assert_eq!(path.map(|(_, v)| v.expose().as_str()), Some("/opt/bin"));

        let mut bad = launch();
        bad.extra_args = vec!["--public".into(), "/".into()];
        assert!(matches!(
            build(&whisper, bad),
            Err(SidecarSpecError::ReservedArgs(_))
        ));
        whisper.capabilities.push("chat".into());
        assert!(build(&whisper, launch()).is_err());
    }

    fn build(model: &ModelRow, launch: SidecarLaunch) -> Result<SidecarSpec, SidecarSpecError> {
        SidecarSpec::build(model, launch, |name| Some(format!("{name}-value")))
    }

    #[test]
    fn every_slot_gets_the_whole_context_window() {
        for (ctx, parallel, total) in [(8192, 1, 8192), (8192, 2, 16384), (4096, 4, 16384)] {
            let mut model = row();
            model.ctx_size = ctx;
            model.settings.parallel = parallel;
            let args = build(&model, launch()).unwrap().args;
            let at = |flag: &str| {
                let i = args.iter().position(|a| a == flag).unwrap();
                args[i + 1].parse::<u32>().unwrap()
            };
            assert_eq!(at("--ctx-size"), total);
            assert_eq!(at("--parallel"), parallel);
            assert_eq!(at("--ctx-size") / at("--parallel"), ctx);
        }
        assert_eq!(kv_cache_tokens(u32::MAX, 2), u32::MAX);
        assert_eq!(kv_cache_tokens(8192, 0), 8192);
    }

    #[test]
    fn sidecar_spawn_args_bind_loopback() {
        let mut model = row();
        model.settings.extra_args = vec!["--threads".into(), "4".into()];
        model.settings.cache_type_k = Some("q8_0".into());
        let mut with = launch();
        with.mmproj_file = Some("/models/p.gguf".into());
        with.extra_args = vec!["--no-warmup".into()];
        let spec = build(&model, with).unwrap();
        let expected = "--host 127.0.0.1 --port 4242 -m /models/m.gguf --alias m --no-webui \
                        --metrics --fit off --ctx-size 16384 --parallel 2 --n-gpu-layers all \
                        --jinja --mmproj /models/p.gguf --cache-type-k q8_0 --no-warmup --threads 4";
        assert_eq!(spec.args.join(" "), expected);
        assert_eq!(spec.args.iter().filter(|a| *a == "--host").count(), 1);

        for args in [["--host", "0.0.0.0"], ["--host=0.0.0.0", "x"]] {
            let mut global = launch();
            global.extra_args = args.map(str::to_owned).to_vec();
            assert!(matches!(
                build(&row(), global),
                Err(SidecarSpecError::ReservedArgs(_))
            ));
            let mut model = row();
            model.settings.extra_args = args.map(str::to_owned).to_vec();
            assert!(matches!(
                build(&model, launch()),
                Err(SidecarSpecError::ReservedArgs(_))
            ));
        }
    }

    #[test]
    fn embedding_models_only_embed() {
        let mut model = row();
        model.capabilities = vec!["embeddings".into()];
        assert!(build(&model, launch()).is_err(), "pooling missing");
        model.settings.pooling = Some(Pooling::Last);
        let args = build(&model, launch()).unwrap().args.join(" ");
        assert!(args.ends_with("--embedding --pooling last"), "{args}");
        model.capabilities.push("chat".into());
        assert!(build(&model, launch()).is_err());
        let mut chat = row();
        chat.settings.pooling = Some(Pooling::Last);
        assert!(build(&chat, launch()).is_err());
        chat.settings.pooling = None;
        chat.settings.cache_type_v = Some("--host".into());
        assert!(build(&chat, launch()).is_err());
    }

    #[test]
    fn every_spawn_has_a_fresh_key_kept_out_of_argv_and_debug() {
        let [a, b] = [(); 2].map(|()| build(&row(), launch()).unwrap());
        let key = a.api_key.expose();
        assert_ne!(key, b.api_key.expose());
        assert_eq!(URL_SAFE_NO_PAD.decode(key).unwrap().len(), 32);
        assert!(!a.args.iter().any(|arg| arg.contains(key)));
        assert!(!format!("{a:?} {:?}", a.args).contains(key));
    }

    /// Runs `/usr/bin/env` as the child: this test process has `PATH`, `CARGO_*` and more, and
    /// none of it may arrive. Unix: the expected list is the Unix one.
    #[cfg(unix)]
    #[tokio::test]
    async fn sidecar_env_is_cleared() {
        assert!(std::env::var_os("PATH").is_some());
        let mut with = launch();
        with.env_passthrough = vec!["CUDA_VISIBLE_DEVICES".into()];
        let mut spec = build(&row(), with).unwrap();
        spec.args.clear();
        let output = spec.command().output().await.unwrap();
        let text = String::from_utf8(output.stdout).unwrap();
        // macOS adds this one itself.
        let mut vars: Vec<&str> = text
            .lines()
            .filter(|l| !l.starts_with("__CF_USER_TEXT_ENCODING"))
            .collect();
        vars.sort_unstable();
        let key = format!("LLAMA_API_KEY={}", spec.api_key.expose());
        let expected = [
            "CUDA_VISIBLE_DEVICES=CUDA_VISIBLE_DEVICES-value",
            "HOME=HOME-value",
            "LANG=LANG-value",
            "LC_ALL=LC_ALL-value",
            &key,
            "TMPDIR=TMPDIR-value",
        ];
        assert_eq!(vars, expected);

        let mut bad = launch();
        bad.env_passthrough = vec!["LLAMA_ARG_HOST".into()];
        assert!(matches!(
            build(&row(), bad),
            Err(SidecarSpecError::ReservedEnv(_))
        ));
    }
}
