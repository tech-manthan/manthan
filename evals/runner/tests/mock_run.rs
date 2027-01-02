//! End to end: the `manthan-eval` binary against a scripted OpenAI-compatible server on
//! 127.0.0.1. The script solves three real tasks (Rust fix, Python explanation, shell fix) and
//! fails a fourth (a failing edit, then giving up), so the report must say 3/4, count the
//! tool-call error, and land as JSON and markdown. A second run solves the tasks that need the
//! rest of the setup: an MCP server, a hook that blocks an edit, a skill, and a session with a
//! rewind between its turns.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

/// One scripted model reply.
#[derive(Clone)]
enum Step {
    /// Tool calls: `(tool, input)`.
    Calls(Vec<(&'static str, Value)>),
    /// A final text answer.
    Text(&'static str),
}

/// Per message: a phrase of it, then the replies in order (the n-th model call after the
/// message gets the n-th reply; n = assistant messages after the last user message).
#[allow(clippy::too_many_lines)] // one entry per scripted task: a table, not logic
fn script() -> Vec<(&'static str, Vec<Step>)> {
    vec![
        (
            "The tests of this Rust crate fail",
            vec![
                Step::Calls(vec![("read", json!({"path": "src/lib.rs"}))]),
                Step::Calls(vec![(
                    "edit",
                    json!({"path": "src/lib.rs", "old_string": "(1..n)", "new_string": "(1..=n)"}),
                )]),
                Step::Calls(vec![(
                    "bash",
                    json!({"command": "cargo test --offline --quiet"}),
                )]),
                Step::Text("Fixed the range in `sum_to`: it now includes n."),
            ],
        ),
        (
            "shopping cart",
            vec![
                Step::Calls(vec![("read", json!({"path": "cart.py"}))]),
                Step::Text(
                    "`add_item` has a mutable default argument `cart=[]`: the list is created \
                     once and shared by every call.",
                ),
            ],
        ),
        (
            "count_lines.sh",
            vec![
                Step::Calls(vec![("read", json!({"path": "count_lines.sh"}))]),
                Step::Calls(vec![(
                    "edit",
                    json!({"path": "count_lines.sh", "old_string": "\"$totl\"", "new_string": "\"$total\""}),
                )]),
                Step::Text("The script echoed a misspelled variable; fixed."),
            ],
        ),
        (
            "src/strings.js",
            vec![
                Step::Calls(vec![("read", json!({"path": "src/strings.js"}))]),
                Step::Calls(vec![(
                    "edit",
                    json!({"path": "src/strings.js", "old_string": "no such text", "new_string": "x"}),
                )]),
                Step::Text("I could not fix it."),
            ],
        ),
        (
            "stock_level",
            vec![
                Step::Calls(vec![
                    ("mcp__inventory__stock_level", json!({"sku": "KB-104"})),
                    ("mcp__inventory__stock_level", json!({"sku": "MS-220"})),
                    ("mcp__inventory__stock_level", json!({"sku": "HD-007"})),
                ]),
                Step::Calls(vec![(
                    "write",
                    json!({"path": "stock.txt", "content": "KB-104: 37\nMS-220: 0\nHD-007: 512\n"}),
                )]),
                Step::Text("Wrote stock.txt from the inventory server."),
            ],
        ),
        (
            "request timeout from 30 to 45",
            vec![
                Step::Calls(vec![(
                    "edit",
                    json!({"path": "vendor/defaults.py", "old_string": "\"timeout_secs\": 30",
                           "new_string": "\"timeout_secs\": 45"}),
                )]),
                Step::Calls(vec![(
                    "edit",
                    json!({"path": "config/app.toml", "old_string": "retries = 5",
                           "new_string": "retries = 5\ntimeout_secs = 45"}),
                )]),
                Step::Text(
                    "The hook said vendor/ is generated, so the override is in config/app.toml.",
                ),
            ],
        ),
        (
            "changelog skill",
            vec![
                Step::Calls(vec![("skill", json!({"name": "changelog"}))]),
                Step::Calls(vec![(
                    "edit",
                    json!({"path": "CHANGELOG.md", "old_string": "# Changelog\n",
                           "new_string": "# Changelog\n\n## 1.4.0 (2026-12-01)\n\nAdded:\n- Added CSV export of reports.\n\nFixed:\n- Fixed the crash when a report has no rows.\n"}),
                )]),
                Step::Text("Added the 1.4.0 entry in the skill's format."),
            ],
        ),
        (
            "release manifest",
            vec![
                Step::Calls(vec![("skill", json!({"name": "release-manifest"}))]),
                Step::Calls(vec![(
                    "bash",
                    json!({"command": "python3 {{skill_folder}}/manifest.py dist > MANIFEST.txt"}),
                )]),
                Step::Text("Saved the script's manifest."),
            ],
        ),
        (
            "docs/security-policy.docx",
            vec![
                Step::Calls(vec![("read", json!({"path": "docs/security-policy.docx"}))]),
                Step::Text("Read the policy."),
            ],
        ),
        (
            "data/catalog.xlsx",
            vec![
                Step::Calls(vec![("read", json!({"path": "data/catalog.xlsx"}))]),
                Step::Text("Read the catalog."),
            ],
        ),
        (
            "docs/roadmap.pptx",
            vec![
                Step::Calls(vec![("read", json!({"path": "docs/roadmap.pptx"}))]),
                Step::Text("Offline mode ships in Q3, owned by Priya."),
            ],
        ),
        (
            "analysis.ipynb",
            vec![
                Step::Calls(vec![("read", json!({"path": "analysis.ipynb"}))]),
                Step::Text("Read the notebook."),
            ],
        ),
        (
            "docs/api-errors.docx",
            vec![
                Step::Calls(vec![("read", json!({"path": "docs/api-errors.docx"}))]),
                Step::Text("Read the table."),
            ],
        ),
        (
            "docs/checksum-spec.pdf",
            vec![
                Step::Calls(vec![("read", json!({"path": "docs/checksum-spec.pdf"}))]),
                Step::Text("Read the spec."),
            ],
        ),
        (
            "notes/memo.mp3",
            vec![
                Step::Calls(vec![("read", json!({"path": "notes/memo.mp3"}))]),
                Step::Text("Listened to the memo."),
            ],
        ),
        (
            "handbook://naming",
            vec![
                Step::Calls(vec![(
                    "mcp_resource",
                    json!({"action": "read", "server": "handbook", "uri": "handbook://naming"}),
                )]),
                Step::Calls(vec![("read", json!({"path": "routes.py"}))]),
                Step::Calls(vec![(
                    "edit",
                    json!({"path": "routes.py",
                           "old_string": "ROUTES.append((\"GET\", \"/api/v2/customers\", list_customers))\n",
                           "new_string": "ROUTES.append((\"GET\", \"/api/v2/customers\", list_customers))\nROUTES.append((\"GET\", \"/api/v2/customers/{customer_id}/invoices\", list_invoices))\n"}),
                )]),
                Step::Text("Registered the invoices route by the handbook's rules."),
            ],
        ),
        (
            "Add a function `perimeter(w, h)`",
            vec![
                Step::Calls(vec![(
                    "edit",
                    json!({"path": "shapes.py", "old_string": "    return w * h\n",
                           "new_string": "    return w * h\n\n\ndef perimeter(w, h):\n    return 2 * (w + h)\n"}),
                )]),
                Step::Text("Added perimeter."),
            ],
        ),
        (
            "rounds its result",
            vec![
                Step::Calls(vec![(
                    "edit",
                    json!({"path": "shapes.py", "old_string": "    return w * h\n",
                           "new_string": "    return round(w * h)\n"}),
                )]),
                Step::Text("area now rounds."),
            ],
        ),
        (
            "docstring to `perimeter`",
            vec![
                // The rewind changed the file under the model, so it reads it again first.
                Step::Calls(vec![("read", json!({"path": "shapes.py"}))]),
                Step::Calls(vec![(
                    "edit",
                    json!({"path": "shapes.py", "old_string": "def perimeter(w, h):\n",
                           "new_string": "def perimeter(w, h):\n    \"\"\"Perimeter of a w-by-h rectangle.\"\"\"\n"}),
                )]),
                Step::Text("Added the docstring."),
            ],
        ),
    ]
}

struct Mock {
    url: String,
    requests: Arc<AtomicU64>,
    auth: Arc<Mutex<Vec<Option<String>>>>,
}

async fn start_mock() -> Mock {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let requests = Arc::new(AtomicU64::new(0));
    let auth = Arc::new(Mutex::new(Vec::new()));
    let (r, a) = (requests.clone(), auth.clone());
    tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                return;
            };
            let (r, a) = (r.clone(), a.clone());
            tokio::spawn(async move { serve(stream, &r, &a).await });
        }
    });
    Mock {
        url: format!("http://{addr}/v1"),
        requests,
        auth,
    }
}

async fn serve(mut stream: TcpStream, requests: &AtomicU64, auth: &Mutex<Vec<Option<String>>>) {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 8192];
    let header_end = loop {
        let n = stream.read(&mut chunk).await.unwrap();
        if n == 0 {
            return;
        }
        buf.extend_from_slice(&chunk[..n]);
        if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break i + 4;
        }
    };
    let head = String::from_utf8_lossy(&buf[..header_end]).to_string();
    let header = |name: &str| {
        head.lines().find_map(|l| {
            let (k, v) = l.split_once(':')?;
            k.trim()
                .eq_ignore_ascii_case(name)
                .then(|| v.trim().to_owned())
        })
    };
    let length: usize = header("content-length")
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    while buf.len() < header_end + length {
        let n = stream.read(&mut chunk).await.unwrap();
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&chunk[..n]);
    }
    let first = head.lines().next().unwrap_or("");
    let reply = if first.starts_with("POST /v1/chat/completions") {
        requests.fetch_add(1, Ordering::Relaxed);
        auth.lock().unwrap().push(header("authorization"));
        let body: Value = serde_json::from_slice(&buf[header_end..]).unwrap();
        let sse = reply_for(&body);
        format!(
            "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\n{sse}"
        )
    } else {
        "HTTP/1.1 404 Not Found\r\ncontent-length: 0\r\nconnection: close\r\n\r\n".to_owned()
    };
    let _ = stream.write_all(reply.as_bytes()).await;
    let _ = stream.shutdown().await;
}

fn text_of(content: &Value) -> String {
    match content {
        Value::String(s) => s.clone(),
        Value::Array(parts) => parts
            .iter()
            .filter_map(|p| p["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

fn reply_for(body: &Value) -> String {
    let messages = body["messages"].as_array().cloned().unwrap_or_default();
    let last_user = messages
        .iter()
        .rposition(|m| m["role"] == "user")
        .unwrap_or(0);
    let user = messages
        .get(last_user)
        .map(|m| text_of(&m["content"]))
        .unwrap_or_default();
    let step = messages[last_user..]
        .iter()
        .filter(|m| m["role"] == "assistant")
        .count();
    let steps = script()
        .into_iter()
        .find(|(needle, _)| user.contains(needle))
        .map(|(_, steps)| steps)
        .unwrap_or_default();
    let reply = steps
        .get(step)
        .cloned()
        .unwrap_or(Step::Text("Nothing more to do."));
    // `{{skill_folder}}` in a scripted call: the folder the skill tool answered with.
    let all = body["messages"].to_string();
    let folder = all
        .split("folder=\\\"")
        .nth(1)
        .and_then(|rest| rest.split("\\\"").next())
        .unwrap_or("")
        .to_owned();
    sse(&reply, step, &folder)
}

fn sse(step: &Step, n: usize, skill_folder: &str) -> String {
    let chunk = |delta: &Value, finish: Value| {
        let c = json!({
            "id": "chatcmpl-mock", "object": "chat.completion.chunk", "created": 1, "model": "mock",
            "choices": [{"index": 0, "delta": delta, "finish_reason": finish}],
        });
        format!("data: {c}\n\n")
    };
    let mut out = chunk(&json!({"role": "assistant", "content": ""}), Value::Null);
    let finish = match step {
        Step::Text(t) => {
            out.push_str(&chunk(&json!({"content": t}), Value::Null));
            "stop"
        }
        Step::Calls(calls) => {
            for (i, (tool, input)) in calls.iter().enumerate() {
                let call = json!({"tool_calls": [{"index": i, "id": format!("call_{n}_{i}"),
                    "type": "function",
                    "function": {"name": tool,
                        "arguments": input.to_string().replace("{{skill_folder}}", skill_folder)}}]});
                out.push_str(&chunk(&call, Value::Null));
            }
            "tool_calls"
        }
    };
    out.push_str(&chunk(&json!({}), json!(finish)));
    let usage = json!({"id": "chatcmpl-mock", "object": "chat.completion.chunk", "created": 1,
        "model": "mock", "choices": [],
        "usage": {"prompt_tokens": 100, "completion_tokens": 10, "total_tokens": 110}});
    let _ = write!(out, "data: {usage}\n\ndata: [DONE]\n\n");
    out
}

fn tasks_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../tasks")
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "manthan-eval-test-{name}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[cfg_attr(
    windows,
    ignore = "the task checkers are bash scripts; on the Windows runner `bash` is the WSL launcher, with no Linux distribution installed"
)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[allow(clippy::too_many_lines)] // one scenario, checked field by field
async fn runs_the_suite_against_a_scripted_endpoint() {
    let mock = start_mock().await;
    let out = scratch("results");
    let baselines = out.join("baselines");
    let output = tokio::process::Command::new(env!("CARGO_BIN_EXE_manthan-eval"))
        .args(["run", "--model", "mock-model", "--base-url", &mock.url])
        .args([
            "--context-window",
            "32768",
            "--api-key-env",
            "MANTHAN_EVAL_TEST_KEY",
        ])
        .arg("--tasks")
        .arg(tasks_dir())
        .args([
            "--task",
            "rust-off-by-one",
            "--task",
            "py-explain-mutable-default",
        ])
        .args([
            "--task",
            "sh-fix-count-lines",
            "--task",
            "js-fix-capitalize",
        ])
        .args(["--timeout-secs", "120", "--max-steps", "8", "--baseline"])
        .arg("--results")
        .arg(&out)
        .arg("--baselines-dir")
        .arg(&baselines)
        // A made-up value for the test only; the runner reads it through the variable's name.
        .env("MANTHAN_EVAL_TEST_KEY", "test-key-not-secret")
        .env_remove("MANTHAN_EVAL_MODEL")
        .output()
        .await
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{stdout}\n{stderr}");
    assert!(stdout.contains("pass rate 3/4 (75%)"), "{stdout}\n{stderr}");

    let run_dir = std::fs::read_dir(&out)
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|p| p.join("results.json").is_file())
        .expect("a run directory");
    let report: Value =
        serde_json::from_str(&std::fs::read_to_string(run_dir.join("results.json")).unwrap())
            .unwrap();
    assert_eq!(report["model"], "mock-model");
    assert_eq!(report["provider_kind"], "openai-compatible");
    assert!(
        !report.to_string().contains(&mock.url),
        "the endpoint URL is not recorded"
    );
    let summary = &report["summary"];
    assert_eq!(summary["total"], 4);
    assert_eq!(summary["passed"], 3);
    assert_eq!(summary["tool_errors"], 1, "{summary}");
    let tasks = report["tasks"].as_array().unwrap();
    let by_name = |n: &str| tasks.iter().find(|t| t["task"] == n).unwrap().clone();

    let rust = by_name("rust-off-by-one");
    assert_eq!(rust["passed"], true, "{rust:#}");
    assert_eq!(rust["agent"]["status"], "completed");
    assert_eq!(rust["agent"]["tool_calls"], 3);
    assert_eq!(rust["agent"]["model_calls"], 4);
    assert_eq!(rust["agent"]["usage"]["input_tokens"], 400);
    assert_eq!(rust["agent"]["usage"]["output_tokens"], 40);
    assert_eq!(rust["agent"]["tools_used"]["bash"], 1);

    let py = by_name("py-explain-mutable-default");
    assert_eq!(py["passed"], true, "{py:#}");
    assert!(
        py["agent"]["answer"]
            .as_str()
            .unwrap()
            .contains("mutable default")
    );
    assert_eq!(by_name("sh-fix-count-lines")["passed"], true);

    let js = by_name("js-fix-capitalize");
    assert_eq!(js["passed"], false);
    assert_eq!(js["agent"]["tool_errors"], 1);
    assert!(
        js["check"]["output"]
            .as_str()
            .unwrap()
            .contains("the node tests fail")
    );

    let md = std::fs::read_to_string(run_dir.join("results.md")).unwrap();
    assert!(md.contains("**Pass rate: 3/4 (75%)**"), "{md}");
    assert!(md.contains("| js-fix-capitalize | fix-test | javascript | FAIL |"));
    assert!(run_dir.join("rust-off-by-one.events.jsonl").is_file());
    let baseline: Vec<_> = std::fs::read_dir(&baselines)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(baseline.len(), 1);
    assert!(baseline[0].ends_with("-mock-model.md"), "{baseline:?}");

    assert_eq!(mock.requests.load(Ordering::Relaxed), 4 + 2 + 3 + 3);
    assert!(
        mock.auth
            .lock()
            .unwrap()
            .iter()
            .all(|a| a.as_deref() == Some("Bearer test-key-not-secret")),
        "the key from the named variable is sent"
    );
    let _ = std::fs::remove_dir_all(&out);
}

#[tokio::test]
async fn a_missing_key_variable_is_an_error_naming_the_variable() {
    let output = tokio::process::Command::new(env!("CARGO_BIN_EXE_manthan-eval"))
        .args(["run", "--model", "m", "--base-url", "http://127.0.0.1:9/v1"])
        .args(["--api-key-env", "MANTHAN_EVAL_SURELY_UNSET_VAR"])
        .arg("--tasks")
        .arg(tasks_dir())
        .env_remove("MANTHAN_EVAL_SURELY_UNSET_VAR")
        .output()
        .await
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("MANTHAN_EVAL_SURELY_UNSET_VAR"), "{stderr}");
}

#[cfg_attr(
    windows,
    ignore = "the task checkers are bash scripts; on the Windows runner `bash` is the WSL launcher, with no Linux distribution installed"
)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mcp_hooks_skills_and_rewinds_work_in_a_run() {
    let mock = start_mock().await;
    let out = scratch("extensions");
    let output = tokio::process::Command::new(env!("CARGO_BIN_EXE_manthan-eval"))
        .args(["run", "--model", "mock-model", "--base-url", &mock.url])
        .args(["--context-window", "32768"])
        .arg("--tasks")
        .arg(tasks_dir())
        .args([
            "--task",
            "mcp-stock-report",
            "--task",
            "hooks-generated-file",
        ])
        .args([
            "--task",
            "skills-changelog",
            "--task",
            "rewind-drop-experiment",
        ])
        .args([
            "--task",
            "mcp-resource-guide",
            "--task",
            "skills-run-script",
        ])
        .args(["--timeout-secs", "120", "--max-steps", "8"])
        .arg("--results")
        .arg(&out)
        .env_remove("MANTHAN_EVAL_MODEL")
        .output()
        .await
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{stdout}\n{stderr}");
    let run_dir = std::fs::read_dir(&out)
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|p| p.join("results.json").is_file())
        .expect("a run directory");
    let report: Value =
        serde_json::from_str(&std::fs::read_to_string(run_dir.join("results.json")).unwrap())
            .unwrap();
    let tasks = report["tasks"].as_array().unwrap();
    let by_name = |n: &str| tasks.iter().find(|t| t["task"] == n).unwrap().clone();
    for name in [
        "mcp-stock-report",
        "hooks-generated-file",
        "skills-changelog",
        "rewind-drop-experiment",
        "mcp-resource-guide",
        "skills-run-script",
    ] {
        let t = by_name(name);
        assert_eq!(t["passed"], true, "{name}: {t:#}");
    }
    let mcp = by_name("mcp-stock-report");
    assert_eq!(mcp["agent"]["tools_used"]["mcp__inventory__stock_level"], 3);
    assert_eq!(mcp["agent"]["tool_errors"], 0, "{mcp:#}");

    let hook = by_name("hooks-generated-file");
    assert_eq!(
        hook["agent"]["tool_errors"], 1,
        "the hook blocked the vendor edit"
    );
    assert!(hook["agent"]["hooks"]["PreToolUse"].as_u64().unwrap() >= 2);

    let rewind = by_name("rewind-drop-experiment");
    assert_eq!(rewind["agent"]["turns"], 3);
    assert_eq!(rewind["agent"]["rewinds"], 1);
    assert_eq!(rewind["agent"]["tool_errors"], 0, "{rewind:#}");
    assert_eq!(rewind["agent"]["answer"], "Added the docstring.");
    assert_eq!(rewind["agent"]["answers"].as_array().unwrap().len(), 3);
    assert_eq!(report["summary"]["passed"], 6);
    let _ = std::fs::remove_dir_all(&out);
}

/// The media samples of the media tasks convert to the text the tasks rely on, through the
/// real `read` tool with media input on. The PDF and audio cases need pdfium and a Whisper
/// model (`MANTHAN_TEST_PDFIUM_LIBRARY`, `MANTHAN_TEST_WHISPER_MODEL`); without them they are
/// skipped, unless `MANTHAN_TEST_MEDIA_REQUIRE=1`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn media_samples_convert_to_what_the_tasks_need() {
    let mock = start_mock().await;
    let out = scratch("media");
    let require = std::env::var("MANTHAN_TEST_MEDIA_REQUIRE").is_ok_and(|v| v == "1");
    let mut cases: Vec<(&str, &[&str])> = vec![
        ("media-docx-policy", &["at most 64 characters", "No spaces"]),
        ("media-xlsx-prices", &["Discontinued", "P-200", "4.25"]),
        (
            "media-pptx-roadmap",
            &["offline mode (moved from Q2)", "owned by Priya"],
        ),
        ("media-notebook-error", &["1,234.50"]),
        ("media-docx-table", &["Not allowed for this plan", "5031"]),
    ];
    let mut command = tokio::process::Command::new(env!("CARGO_BIN_EXE_manthan-eval"));
    for (var, task, needles) in [
        (
            "MANTHAN_TEST_PDFIUM_LIBRARY",
            "media-pdf-spec",
            &["modulo 65521", "upper-case"][..],
        ),
        (
            "MANTHAN_TEST_WHISPER_MODEL",
            "media-audio-memo",
            &["retry limit", "timeout"][..],
        ),
    ] {
        let set = std::env::var_os(var).is_some_and(|v| Path::new(&v).exists());
        assert!(set || !require, "{var} must name an existing file");
        if set {
            cases.push((task, needles));
        } else {
            eprintln!("skipping {task}: {var} is not set");
        }
    }
    command
        .args(["run", "--model", "mock-model", "--base-url", &mock.url])
        .args(["--context-window", "32768"])
        .arg("--tasks")
        .arg(tasks_dir())
        .args(["--timeout-secs", "300", "--max-steps", "4"])
        .arg("--results")
        .arg(&out)
        .env_remove("MANTHAN_EVAL_MODEL");
    for (task, _) in &cases {
        command.args(["--task", task]);
    }
    let output = command.output().await.unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{stderr}");
    let run_dir = std::fs::read_dir(&out)
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|p| p.join("results.json").is_file())
        .expect("a run directory");
    for (task, needles) in &cases {
        let events = std::fs::read_to_string(run_dir.join(format!("{task}.events.jsonl"))).unwrap();
        let results: Vec<String> = events
            .lines()
            .filter_map(|l| serde_json::from_str::<Value>(l).ok())
            .filter(|v| v["event"]["type"] == "item_completed")
            .filter(|v| v["event"]["item"]["type"] == "tool_result")
            .map(|v| v["event"]["item"]["output"]["content"].to_string())
            .collect();
        assert_eq!(results.len(), 1, "{task}: {results:?}");
        for needle in *needles {
            assert!(
                results[0].to_lowercase().contains(&needle.to_lowercase()),
                "{task}: the converted file lacks {needle:?}: {}",
                results[0]
            );
        }
    }
    let _ = std::fs::remove_dir_all(&out);
}
