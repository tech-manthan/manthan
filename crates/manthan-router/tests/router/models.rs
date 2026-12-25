//! Names, aliases, access and effective limits.

use std::collections::BTreeMap;
use std::time::Duration;

use manthan_db::testing::MemoryDb;
use manthan_db::{NewFlagRule, PlanLimits};
use manthan_flags::{EvalContext, FlagAdmin as _, FlagService, FlagServiceOptions};
use manthan_protocol::error::ErrorCode;
use manthan_protocol::ids::UserId;
use manthan_protocol::manthan::admin::BackendKind;
use manthan_protocol::manthan::flags::RuleMatch;
use manthan_router::{QueueRouter, Router as _, RouterDeps};
use pretty_assertions::assert_eq;
use serde_json::{Value, json};
use std::sync::Arc;
use uuid::Uuid;

use crate::bench::{Bench, MIDNIGHT, model, plan, request, settle};

struct Setup {
    router: QueueRouter,
    flags: Arc<FlagService>,
    repos: manthan_db::Repos,
}

impl Setup {
    /// Models `a` (aliases `fast`, `org/fast:1`) and `b`, with the real flag service.
    async fn new() -> Self {
        let repos = MemoryDb::repos();
        let aliases = ["fast", "org/fast:1"].map(|a| (a.to_owned(), "a".to_owned()));
        let sync = repos
            .models
            .sync_config(vec![model("a"), model("b")], aliases.into(), MIDNIGHT);
        sync.await.unwrap();
        let rows = repos.models.list(false).await.unwrap();
        let options = FlagServiceOptions {
            file: None,
            env: BTreeMap::new(),
            models: rows.iter().map(Into::into).collect(),
            turnstile_configured: false,
            poll_interval: Duration::ZERO,
        };
        let flags = FlagService::start(repos.flags.clone(), options).await;
        let flags = flags.unwrap();
        let deps = RouterDeps {
            models: repos.models.clone(),
            flags: flags.clone(),
            ..Bench::new(1).await.deps()
        };
        Self {
            router: QueueRouter::start(deps).await.unwrap(),
            flags,
            repos,
        }
    }

    async fn set(&self, key: &str, value: Value) {
        let flags = &self.repos.flags;
        flags
            .set_override(key, &value, "", None, MIDNIGHT)
            .await
            .unwrap();
        self.flags.refresh().await.unwrap();
    }

    fn resolve(
        &self,
        name: &str,
        who: &EvalContext,
        plan: &PlanLimits,
    ) -> Result<String, ErrorCode> {
        self.router.resolve_model(name, who, plan).map(|m| m.name)
    }

    fn ids(&self, who: &EvalContext, plan: &PlanLimits) -> Vec<String> {
        let list = self.router.list_models(who, plan);
        list.data.into_iter().map(|m| m.id).collect()
    }
}

#[tokio::test]
async fn names_and_aliases_resolve() {
    let s = Setup::new().await;
    let (who, plan) = (EvalContext::default(), plan());
    let m = s.router.resolve_model("org/fast:1", &who, &plan).unwrap();
    assert_eq!((m.name.as_str(), m.requested.as_str()), ("a", "org/fast:1"));
    // The mock constrains output, so `json_schema` comes with `chat`.
    assert_eq!(m.capabilities, ["chat", "json_schema"]);
    assert_eq!(s.resolve("b", &who, &plan), Ok("b".to_owned()));
    for unknown in ["", "c", "A", "Fast"] {
        assert_eq!(
            s.resolve(unknown, &who, &plan),
            Err(ErrorCode::ModelNotFound)
        );
    }

    let list = s.router.list_models(&who, &plan);
    let list = serde_json::to_value(list).unwrap();
    let entry = |id: &str, alias: bool| {
        let mut manthan = json!({"capabilities": ["chat"], "max_context": 4096, "state": "ready"});
        if alias {
            manthan["alias_of"] = "a".into();
        }
        json!({"id": id, "object": "model", "created": 1_797_638_400, "owned_by": "manthan",
            "manthan": manthan})
    };
    let data = [
        entry("a", false),
        entry("b", false),
        entry("fast", true),
        entry("org/fast:1", true),
    ];
    assert_eq!(list, json!({"object": "list", "data": data}));
    s.set("models.list_aliases", json!(false)).await;
    assert_eq!(s.ids(&who, &plan), ["a", "b"]);
    assert_eq!(s.resolve("fast", &who, &plan), Ok("a".to_owned()));
}

#[tokio::test]
async fn access_follows_flags_and_plans() {
    let s = Setup::new().await;
    let (open, blocked) = (UserId::new_v7(), UserId::new_v7());
    let who = |user| EvalContext {
        user_id: Some(user),
        ..EvalContext::default()
    };
    let rule = NewFlagRule {
        id: Uuid::now_v7(),
        flag_key: "models.a.enabled".to_owned(),
        priority: 0,
        condition: RuleMatch {
            users: Some(vec![blocked]),
            ..RuleMatch::default()
        },
        value: json!(false),
        enabled: true,
        description: String::new(),
        created_by: None,
        created_at: MIDNIGHT,
    };
    s.repos.flags.create_rule(rule).await.unwrap();
    s.flags.refresh().await.unwrap();
    let all = plan();
    assert_eq!(
        s.resolve("fast", &who(blocked), &all),
        Err(ErrorCode::ModelNotFound)
    );
    assert_eq!(s.ids(&who(blocked), &all), ["b"]);
    assert_eq!(s.resolve("fast", &who(open), &all), Ok("a".to_owned()));

    // The plan must list the model, and the model the plan.
    let only_b = PlanLimits {
        allowed_models: vec!["b".to_owned()],
        ..plan()
    };
    assert_eq!(
        s.resolve("fast", &who(open), &only_b),
        Err(ErrorCode::ModelNotAllowed)
    );
    assert_eq!(s.ids(&who(open), &only_b), ["b"]);
    s.set("models.b.allowed_plans", json!(["admin"])).await;
    assert_eq!(
        s.resolve("b", &who(open), &only_b),
        Err(ErrorCode::ModelNotAllowed)
    );
    s.set("models.b.allowed_plans", json!(["admin", "member"]))
        .await;
    assert_eq!(s.resolve("b", &who(open), &only_b), Ok("b".to_owned()));
}

#[tokio::test]
async fn the_smallest_limit_applies() {
    let s = Setup::new().await;
    let who = EvalContext::default();
    let limits = |plan: &PlanLimits| {
        let m = s.router.resolve_model("a", &who, plan).unwrap();
        (m.max_context, m.max_output_tokens)
    };
    let wide = PlanLimits {
        max_context: 100_000,
        max_output_tokens: 100_000,
        ..plan()
    };
    assert_eq!(limits(&wide), (4096, 2048), "the model");
    s.set("models.a.max_context", json!(50_000)).await;
    assert_eq!(
        limits(&wide),
        (8192, 2048),
        "ctx_size, the window of one request"
    );
    s.set("models.a.max_context", json!(1000)).await;
    s.set("limits.max_output_tokens", json!(500)).await;
    assert_eq!(limits(&wide), (1000, 500), "the flags");
    let narrow = PlanLimits {
        max_context: 10,
        max_output_tokens: 5,
        ..plan()
    };
    assert_eq!(limits(&narrow), (10, 5), "the plan");
}

#[tokio::test]
async fn reload_shows_new_models_before_the_flags_know_them() {
    let s = Setup::new().await;
    let (who, plan) = (EvalContext::default(), plan());
    let mut remote = model("c");
    remote.backend = BackendKind::OpenaiCompat;
    remote.max_context = 6000;
    let mut off = model("off");
    off.enabled = false;
    let aliases = vec![("fast".to_owned(), "c".to_owned())];
    let sync = s
        .repos
        .models
        .sync_config(vec![remote, off], aliases, MIDNIGHT);
    sync.await.unwrap();
    assert_eq!(s.resolve("fast", &who, &plan), Ok("a".to_owned()));
    s.router.reload_models().await.unwrap();
    let c = s.router.resolve_model("fast", &who, &plan).unwrap();
    assert_eq!((c.name.as_str(), c.max_context), ("c", 6000));
    assert_eq!(s.resolve("a", &who, &plan), Err(ErrorCode::ModelNotFound));
    assert_eq!(s.resolve("off", &who, &plan), Err(ErrorCode::ModelNotFound));
    let ids = s.ids(&who, &plan);
    assert!(ids.contains(&"c".to_owned()) && !ids.contains(&"a".to_owned()));
}

#[tokio::test(start_paused = true)]
async fn requests_in_flight_survive_the_removal_of_their_model() {
    let bench = Bench::new(1).await;
    let plan = plan();
    let running = bench.lease(request(UserId::new_v7(), &plan)).await;
    let queued = bench.admit(request(UserId::new_v7(), &plan)).await;
    bench.router.reload_models().await.unwrap();
    assert_eq!(bench.stats("a"), (1, 1));
    drop(running);
    drop(queued.ready().await.unwrap());
    settle().await;
    bench.router.reload_models().await.unwrap();
    assert_eq!(bench.stats("a"), (0, 0));
}

#[tokio::test]
async fn lora_adapters_and_fallbacks_resolve_behind_their_flags() {
    let s = Setup::new().await;
    let (who, plan) = (EvalContext::default(), plan());
    let mut base = model("c");
    base.backend = BackendKind::OpenaiCompat;
    base.settings.engine = Some(manthan_config::ModelEngine::Vllm);
    base.settings.lora_adapters = vec!["c-sql".to_owned()];
    base.settings.fallbacks = vec!["fast".to_owned(), "gone".to_owned()];
    base.settings.tool_call_format = Some(manthan_config::ToolCallFormat::Hermes);
    let mut other = model("d");
    other.backend = BackendKind::OpenaiCompat;
    let aliases = vec![("fast".to_owned(), "a".to_owned())];
    let sync = s
        .repos
        .models
        .sync_config(vec![model("a"), base, other], aliases, MIDNIGHT);
    sync.await.unwrap();
    s.router.reload_models().await.unwrap();
    assert_eq!(
        s.resolve("c-sql", &who, &plan),
        Err(ErrorCode::ModelNotFound)
    );
    assert!(!s.ids(&who, &plan).contains(&"c-sql".to_owned()));

    s.set("routing.lora_adapters", json!(true)).await;
    let adapter = s.router.resolve_model("c-sql", &who, &plan).unwrap();
    assert_eq!(
        (adapter.name.as_str(), adapter.requested.as_str()),
        ("c", "c-sql")
    );
    assert!(s.ids(&who, &plan).contains(&"c-sql".to_owned()));
    let details = s.router.details(&adapter);
    assert_eq!(details.adapter.as_deref(), Some("c-sql"));
    assert_eq!(
        details.fallbacks,
        ["a"],
        "aliases resolved, unknown names dropped"
    );
    assert_eq!(
        details.tool_call_format,
        Some(manthan_config::ToolCallFormat::Hermes)
    );
    let base = s.router.resolve_model("c", &who, &plan).unwrap();
    assert_eq!(s.router.details(&base).adapter, None);
    assert!(
        base.capabilities.contains(&"json_schema".to_owned()),
        "vLLM"
    );
    let unknown_engine = s.router.resolve_model("d", &who, &plan).unwrap();
    assert_eq!(unknown_engine.capabilities, ["chat"]);
}
