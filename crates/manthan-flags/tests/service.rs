//! The evaluator end to end over the in-memory database and real files.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use manthan_db::testing::MemoryDb;
use manthan_db::{FlagRepo, FlagRulePatch, NewFlagRule};
use manthan_flags::{
    EvalContext, FlagAdmin, FlagError, FlagService, FlagServiceOptions, FlagStartError, Flags,
    FlagsExt, ModelFlagDefaults, OpenFeatureProvider,
};
use manthan_protocol::ids::UserId;
use manthan_protocol::manthan::admin::LoadMode;
use manthan_protocol::manthan::flags::{FlagLayer, RuleMatch};
use manthan_protocol::manthan::{Role, SignupMode};
use manthan_protocol::time::UnixMillis;
use open_feature::provider::FeatureProvider;
use open_feature::{EvaluationContext, EvaluationErrorCode, EvaluationReason};
use pretty_assertions::assert_eq;
use serde_json::{Value, json};
use tempfile::TempDir;
use uuid::Uuid;

struct Setup {
    dir: TempDir,
    db: Arc<MemoryDb>,
    options: FlagServiceOptions,
}

impl Setup {
    fn new(toml: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("manthan.toml");
        std::fs::write(&file, toml).unwrap();
        Self {
            dir,
            db: Arc::new(MemoryDb::new()),
            options: FlagServiceOptions {
                file: Some(file),
                env: BTreeMap::new(),
                models: vec![model("qwen3.5-4b")],
                turnstile_configured: false,
                poll_interval: Duration::ZERO,
            },
        }
    }

    fn env(mut self, name: &str, value: &str) -> Self {
        self.options.env.insert(name.into(), value.into());
        self
    }

    fn write(&self, toml: &str) {
        std::fs::write(self.dir.path().join("manthan.toml"), toml).unwrap();
    }

    async fn start(&self) -> Arc<FlagService> {
        self.try_start().await.unwrap()
    }

    async fn try_start(&self) -> Result<Arc<FlagService>, FlagStartError> {
        FlagService::start(self.db.clone(), self.options.clone()).await
    }

    async fn set(&self, key: &str, value: Value) {
        let now = UnixMillis(1);
        self.db
            .set_override(key, &value, "", None, now)
            .await
            .unwrap();
    }

    async fn rule(&self, key: &str, priority: i32, condition: RuleMatch, value: Value) -> Uuid {
        let id = Uuid::now_v7();
        let new = NewFlagRule {
            id,
            flag_key: key.into(),
            priority,
            condition,
            value,
            enabled: true,
            description: String::new(),
            created_by: None,
            created_at: UnixMillis(1),
        };
        self.db.create_rule(new).await.unwrap();
        id
    }
}

fn model(name: &str) -> ModelFlagDefaults {
    ModelFlagDefaults {
        name: name.into(),
        enabled: true,
        allowed_plans: vec!["*".into()],
        load_mode: LoadMode::OnDemand,
        idle_unload: Duration::from_secs(600),
        max_context: 4096,
    }
}

fn admin() -> EvalContext {
    EvalContext {
        role: Some(Role::Admin),
        ..EvalContext::default()
    }
}

fn roles(role: Role) -> RuleMatch {
    RuleMatch {
        roles: Some(vec![role]),
        ..RuleMatch::default()
    }
}

const ANYONE: EvalContext = EvalContext {
    user_id: None,
    role: None,
    plan: None,
};

#[tokio::test]
async fn later_layers_win_and_explain_shows_them() {
    let key = "limits.max_output_tokens";
    let s = Setup::new("[flags.limits]\nmax_output_tokens = 10\n");
    let flags = s.start().await;
    let source = |f: &FlagService, ctx: &EvalContext| f.evaluate(key, ctx).unwrap().source;
    assert_eq!(source(&flags, &ANYONE), FlagLayer::File);
    let s = s.env("MANTHAN_FLAG_LIMITS__MAX_OUTPUT_TOKENS", "20");
    let flags = s.start().await;
    assert_eq!(source(&flags, &ANYONE), FlagLayer::Env);
    s.set(key, json!(30)).await;
    let id = s.rule(key, 100, roles(Role::Admin), json!(40)).await;
    assert_eq!(flags.limits_max_output_tokens(&ANYONE), 20);
    flags.refresh().await.unwrap();
    assert_eq!(flags.limits_max_output_tokens(&ANYONE), 30);
    assert_eq!(flags.limits_max_output_tokens(&admin()), 40);

    let e = flags.explain(key, &admin()).unwrap();
    let layers: Vec<_> = e
        .layers
        .iter()
        .map(|l| (l.source, l.value.clone()))
        .collect();
    assert_eq!(
        layers,
        [
            (FlagLayer::Default, json!(8192)),
            (FlagLayer::File, json!(10)),
            (FlagLayer::Env, json!(20)),
            (FlagLayer::Override, json!(30)),
            (FlagLayer::Rule, json!(40)),
        ]
    );
    let rule_id = manthan_protocol::ids::RuleId::from_uuid(id).to_string();
    assert_eq!((e.source, e.rule_id), (FlagLayer::Rule, Some(rule_id)));
    assert_eq!(
        flags.explain(key, &ANYONE).unwrap().source,
        FlagLayer::Override
    );

    s.db.clear_override(key).await.unwrap();
    s.db.delete_rule(id).await.unwrap();
    flags.refresh().await.unwrap();
    assert_eq!(source(&flags, &admin()), FlagLayer::Env);
}

#[tokio::test]
async fn rules_run_by_priority_and_db_before_file() {
    let key = "limits.max_images";
    let file_rule = |priority: i32, value: u8| {
        format!(
            "[[flags.rules]]\nflag = \"{key}\"\nmatch = {{ roles = [\"admin\"] }}\n\
             value = {value}\npriority = {priority}\n"
        )
    };
    let s = Setup::new(&(file_rule(100, 1) + &file_rule(50, 2)));
    let id = s.rule(key, 100, roles(Role::Admin), json!(3)).await;
    let flags = s.start().await;
    let e = flags.evaluate(key, &admin()).unwrap();
    assert_eq!((e.value, e.rule_id), (json!(2), Some("rul_file_1".into())));
    let ids: Vec<_> = flags.file_rules(key).into_iter().map(|r| r.id).collect();
    assert_eq!(ids, ["rul_file_0", "rul_file_1"]);

    s.write(&file_rule(100, 1));
    flags.reload_file().await.unwrap();
    flags.reload_file().await.unwrap();
    assert_eq!(flags.limits_max_images(&admin()), 3, "DB first on a tie");
    let off = FlagRulePatch {
        enabled: Some(false),
        ..FlagRulePatch::default()
    };
    s.db.update_rule(id, off, UnixMillis(2)).await.unwrap();
    flags.refresh().await.unwrap();
    assert_eq!(flags.limits_max_images(&admin()), 1);
    assert_eq!(flags.limits_max_images(&ANYONE), 4);
}

#[tokio::test]
async fn targeting_matches_all_fields() {
    let s = Setup::new("");
    let user = UserId::new_v7();
    let condition = RuleMatch {
        users: Some(vec![user]),
        plans: Some(vec!["free".into(), "member".into()]),
        ..RuleMatch::default()
    };
    s.rule("features.vision", 1, condition, json!(false)).await;
    let flags = s.start().await;
    let ctx = |user_id, plan: &str| EvalContext {
        user_id,
        role: None,
        plan: Some(plan.into()),
    };
    assert!(!flags.features_vision(&ctx(Some(user), "free")));
    assert!(flags.features_vision(&ctx(Some(user), "admin")));
    assert!(flags.features_vision(&ctx(Some(UserId::new_v7()), "free")));
    assert!(flags.features_vision(&ctx(None, "free")));
}

#[tokio::test]
async fn percent_rollout_hits_about_its_share_and_is_stable() {
    let s = Setup::new("");
    let quarter = RuleMatch {
        percent: Some(2500),
        ..RuleMatch::default()
    };
    s.rule("features.tools", 1, quarter, json!(false)).await;
    let (a, b) = (s.start().await, s.start().await);
    let mut hits = 0;
    for n in 0..4000_u128 {
        let ctx = EvalContext {
            user_id: Some(UserId::from_uuid(Uuid::from_u128(n))),
            ..EvalContext::default()
        };
        assert_eq!(a.features_tools(&ctx), b.features_tools(&ctx));
        hits += u32::from(!a.features_tools(&ctx));
    }
    assert!((880..=1120).contains(&hits), "{hits} of 4000");
    assert!(a.features_tools(&ANYONE), "no user, no bucket");
}

/// Threat: T-ADM-04
#[tokio::test]
async fn flag_override_wrong_type_rejected() {
    let flags = Setup::new("").start().await;
    for value in [json!("wide_open"), json!(true), json!(null)] {
        let e = flags
            .validate_value("auth.signup.mode", &value)
            .unwrap_err();
        assert!(matches!(e, FlagError::InvalidValue { .. }), "{value}");
    }
    assert!(matches!(
        flags.validate_value("auth.signup.mod", &json!("open")),
        Err(FlagError::Unknown(_))
    ));
    let canonical = flags.validate_value("limits.request_timeout", &json!("90s"));
    assert_eq!(canonical.unwrap(), json!("1m30s"));
}

/// Threat: T-ADM-04
#[tokio::test]
async fn flag_rule_disallowed_scope_rejected() {
    let flags = Setup::new("").start().await;
    let check = |key: &str, c: &RuleMatch, v: Value| flags.validate_rule(key, c, &v);
    let percent = |p| RuleMatch {
        percent: Some(p),
        ..RuleMatch::default()
    };
    let nobody = RuleMatch {
        plans: Some(vec![]),
        ..RuleMatch::default()
    };
    let tools = "features.tools";
    assert!(check("auth.signup.mode", &roles(Role::Admin), json!("open")).is_err());
    assert!(check("features.embeddings", &percent(1), json!(true)).is_err());
    assert!(check(tools, &RuleMatch::default(), json!(true)).is_err());
    assert!(check(tools, &percent(10_001), json!(true)).is_err());
    assert!(check(tools, &nobody, json!(true)).is_err());
    assert!(check(tools, &percent(1), json!("yes")).is_err());
    assert!(check(tools, &percent(10_000), json!(true)).is_ok());
}

#[tokio::test]
async fn start_reports_every_wrong_flag() {
    let s = Setup::new(
        "[flags.auth.signup]\nmode = \"wide\"\nmod = 1\n[flags.models.ghost]\nenabled = true\n\
         [[flags.rules]]\nflag = \"features.tools\"\nmatch = { roles = [\"admin\"], plan = \"x\" }\n\
         value = true\n",
    )
    .env("MANTHAN_FLAG_LIMITS__MAX_IMAGES", "many")
    .env("MANTHAN_FLAG_NOPE", "1")
    .env("MANTHAN_FLAG_MODELS__M__ENABLED", "true")
    .env("MANTHAN_FLAG_AUTH__SIGNUP__CAPTCHA", "turnstile");
    let Err(FlagStartError::Invalid(problems)) = s.try_start().await else {
        panic!("must be rejected");
    };
    let mut keys: Vec<_> = problems.iter().map(|p| p.key.as_str()).collect();
    keys.sort_unstable();
    assert_eq!(
        keys,
        [
            "auth.signup.captcha",
            "auth.signup.mod",
            "auth.signup.mode",
            "limits.max_images",
            "models.m.enabled",
            "nope",
            "rul_file_0",
        ]
    );
    let text = FlagStartError::Invalid(problems).to_string();
    assert!(text.contains("manthan.toml:2"), "{text}");
    assert!(text.contains("MANTHAN_FLAG_NOPE"), "{text}");
}

#[tokio::test]
async fn env_values_may_be_toml_or_plain_text() {
    let flags = Setup::new("")
        .env("MANTHAN_FLAG_AUTH__SIGNUP__MODE", "open")
        .env("MANTHAN_FLAG_AUTH__INVITES__DEFAULT_EXPIRY", "\"3d\"")
        .env("MANTHAN_FLAG_AUTH__INVITES__MAX_EXPIRY", "4d")
        .env("MANTHAN_FLAG_API__EXTRA_PARAMS_ALLOWLIST", "[\"top_k\"]")
        .env("MANTHAN_FLAG_OPS__MAINTENANCE__MESSAGE", "5")
        .env("MANTHAN_FLAG_MODELS__LIST_ALIASES", "false")
        .start()
        .await;
    assert_eq!(flags.auth_signup_mode(&ANYONE), SignupMode::Open);
    let days = |d: Duration| d.as_secs() / 86_400;
    assert_eq!(days(flags.auth_invites_default_expiry(&ANYONE)), 3);
    assert_eq!(days(flags.auth_invites_max_expiry(&ANYONE)), 4);
    assert_eq!(flags.api_extra_params_allowlist(&ANYONE), ["top_k"]);
    assert_eq!(flags.ops_maintenance_message(&ANYONE), "5");
    assert!(!flags.models_list_aliases(&ANYONE));
}

#[tokio::test]
async fn refresh_is_visible_on_return_and_notifies_once_per_change() {
    let s = Setup::new("");
    let flags = s.start().await;
    let mut changes = flags.subscribe();
    changes.mark_unchanged();
    let (_, before) = flags.client_flags(&ANYONE);

    s.set("ops.maintenance.enabled", json!(true)).await;
    flags.refresh().await.unwrap();
    assert!(flags.ops_maintenance_enabled(&ANYONE));
    assert!(changes.has_changed().unwrap());
    let version = *changes.borrow_and_update();
    let (client, after) = flags.client_flags(&ANYONE);
    assert_eq!(client["ops.maintenance.enabled"], json!(true));
    assert!(after > before);
    assert_eq!(after, version);

    flags.refresh().await.unwrap();
    s.set("features.tools", json!(true)).await; // the default: a new layer, so explain changes
    s.set("models.gone.enabled", json!(false)).await; // ignored: no such model
    s.set("limits.max_images", json!("lots")).await; // ignored: wrong type
    flags.refresh().await.unwrap();
    assert_eq!(flags.limits_max_images(&ANYONE), 4);
    assert!(matches!(
        flags.evaluate("models.gone.enabled", &ANYONE),
        Err(FlagError::Unknown(_))
    ));
}

#[tokio::test]
async fn client_flags_are_exactly_the_visible_ones() {
    let flags = Setup::new("").start().await;
    let (client, _) = flags.client_flags(&ANYONE);
    let visible: Vec<String> = flags
        .definitions()
        .into_iter()
        .filter(|(_, d)| d.client_visible)
        .map(|(k, _)| k)
        .collect();
    assert_eq!(client.len(), visible.len());
    assert!(visible.iter().all(|k| client.contains_key(k)));
}

#[tokio::test]
async fn a_bad_file_edit_keeps_the_last_good_values() {
    let s = Setup::new("[flags.limits]\nmax_images = 7\n");
    let flags = s.start().await;
    s.write("[flags.limits]\nmax_images = 8\nmax_tools = \"x\"\n");
    flags.reload_file().await.unwrap();
    let problems = flags.reload_file().await.unwrap_err();
    assert_eq!(problems[0].key, "limits.max_tools");
    assert_eq!(flags.limits_max_images(&ANYONE), 7);
    flags.reload_file().await.expect("reported only once");
    s.write("[flags\n");
    flags.reload_file().await.unwrap();
    assert!(flags.reload_file().await.is_err());
    std::fs::remove_file(s.dir.path().join("manthan.toml")).unwrap();
    flags.reload_file().await.unwrap();
    assert_eq!(flags.limits_max_images(&ANYONE), 7);
    s.write("[flags.limits]\nmax_images = 9\n");
    flags.reload_file().await.unwrap();
    flags.reload_file().await.unwrap();
    assert_eq!(flags.limits_max_images(&ANYONE), 9);
    s.write("");
    flags.reload_file().await.unwrap();
    flags.reload_file().await.unwrap();
    assert_eq!(flags.limits_max_images(&ANYONE), 4);
}

#[tokio::test]
async fn the_watcher_sees_file_edits_and_writes_of_other_processes() {
    let mut s = Setup::new("");
    s.options.poll_interval = Duration::from_millis(20);
    let flags = s.start().await;
    let mut changes = flags.subscribe();
    changes.mark_unchanged();
    let wait = Duration::from_secs(20);
    s.write("[flags.limits]\nmax_images = 9\n");
    tokio::time::timeout(wait, changes.changed())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(flags.limits_max_images(&ANYONE), 9);
    s.set("limits.max_images", json!(10)).await;
    tokio::time::timeout(wait, changes.changed())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(flags.limits_max_images(&ANYONE), 10);
    // The watcher holds no strong reference, so dropping the service ends it.
    drop(flags);
    tokio::time::timeout(wait, changes.changed())
        .await
        .unwrap()
        .unwrap_err();
}

#[tokio::test]
async fn restart_required_flags_keep_their_boot_value() {
    let key = "features.admin_ui";
    let s = Setup::new("");
    let flags = s.start().await;
    assert!(!flags.pending_restart(key));
    s.set(key, json!(false)).await;
    flags.refresh().await.unwrap();
    assert!(flags.features_admin_ui(&ANYONE));
    assert!(flags.pending_restart(key));
    let restarted = s.start().await;
    assert!(!restarted.features_admin_ui(&ANYONE));
    assert!(!restarted.pending_restart(key));
    s.db.clear_override(key).await.unwrap();
    flags.refresh().await.unwrap();
    assert!(!flags.pending_restart(key));
}

#[tokio::test]
async fn model_flags_follow_the_known_models() {
    let toml = "[flags.models.\"qwen3.5-4b\"]\nidle_unload = \"0s\"\n";
    let s = Setup::new(toml);
    let flags = s.start().await;
    assert_eq!(
        flags.model_idle_unload("qwen3.5-4b", &ANYONE),
        Duration::ZERO
    );
    assert_eq!(flags.model_max_context("qwen3.5-4b", &ANYONE), 4096);
    assert_eq!(flags.definitions().len(), 204);

    s.write(&format!("{toml}[flags.models.new]\nenabled = false\n"));
    flags.reload_file().await.unwrap();
    flags.reload_file().await.unwrap();
    assert!(
        flags.evaluate("models.new.enabled", &ANYONE).is_err(),
        "unknown model"
    );
    flags.set_models(vec![model("qwen3.5-4b"), model("new")]);
    assert!(flags.model_enabled("new", &ANYONE));
    flags.reload_file().await.unwrap();
    assert!(!flags.model_enabled("new", &ANYONE));
    flags.set_models(vec![model("new")]);
    assert!(
        flags
            .evaluate("models.qwen3.5-4b.enabled", &ANYONE)
            .is_err()
    );
}

#[tokio::test]
async fn open_feature_provider_maps_types_context_and_errors() {
    let s = Setup::new("");
    s.rule("features.tools", 1, roles(Role::Admin), json!(false))
        .await;
    s.set("limits.max_images", json!(2)).await;
    let provider = OpenFeatureProvider::new(s.start().await);
    let nobody = EvaluationContext::default();
    let admin = EvaluationContext::default()
        .with_targeting_key(UserId::new_v7().to_string())
        .with_custom_field("role", "admin");
    let on = provider
        .resolve_bool_value("features.tools", &nobody)
        .await
        .unwrap();
    assert_eq!(
        (on.value, on.reason),
        (true, Some(EvaluationReason::Default))
    );
    let off = provider
        .resolve_bool_value("features.tools", &admin)
        .await
        .unwrap();
    assert_eq!(
        (off.value, off.reason),
        (false, Some(EvaluationReason::TargetingMatch))
    );
    assert!(off.flag_metadata.unwrap().values.contains_key("rule_id"));
    let int = provider
        .resolve_int_value("limits.max_images", &nobody)
        .await
        .unwrap();
    assert_eq!((int.value, int.reason), (2, Some(EvaluationReason::Static)));
    let text = provider
        .resolve_string_value("auth.session.access_ttl", &nobody)
        .await
        .unwrap();
    assert_eq!(text.value, "15m");
    let list = provider
        .resolve_struct_value("api.extra_params_allowlist", &nobody)
        .await
        .unwrap();
    assert_eq!(list.value.fields["items"].as_array().unwrap().len(), 3);

    let code = |e: open_feature::EvaluationError| e.code;
    let unknown = provider.resolve_bool_value("nope", &nobody).await;
    assert_eq!(
        code(unknown.unwrap_err()),
        EvaluationErrorCode::FlagNotFound
    );
    let float = provider
        .resolve_float_value("limits.max_images", &nobody)
        .await;
    assert_eq!(code(float.unwrap_err()), EvaluationErrorCode::TypeMismatch);
    let bad = EvaluationContext::default().with_targeting_key("bob");
    let bad = provider.resolve_bool_value("features.tools", &bad).await;
    assert_eq!(code(bad.unwrap_err()), EvaluationErrorCode::InvalidContext);
}

/// The example in the spec is a valid `[flags]` section.
#[tokio::test]
async fn the_spec_example_is_accepted() {
    let spec = include_str!("../../../docs/specs/flags.md");
    let example = spec
        .split("## Example `manthan.toml`")
        .nth(1)
        .and_then(|s| s.split("```toml").nth(1))
        .and_then(|s| s.split("```").next())
        .unwrap();
    let mut s = Setup::new(example);
    s.options.models = vec![model("qwen3-8b")];
    let flags = s.start().await;
    assert_eq!(flags.limits_max_output_tokens(&admin()), 32_768);
}

/// An editor that writes in two steps must not reset flags to their defaults in between.
#[tokio::test]
async fn a_file_edit_applies_once_two_polls_agree() {
    let s = Setup::new("[flags.limits]\nmax_images = 7\n");
    let flags = s.start().await;
    assert_eq!(flags.limits_max_images(&ANYONE), 7, "start reads at once");
    s.write("");
    flags.reload_file().await.unwrap();
    assert_eq!(flags.limits_max_images(&ANYONE), 7);
    s.write("[flags.limits]\nmax_images = 8\n");
    flags.reload_file().await.unwrap();
    assert_eq!(flags.limits_max_images(&ANYONE), 7);
    flags.reload_file().await.unwrap();
    assert_eq!(flags.limits_max_images(&ANYONE), 8);
}

#[tokio::test]
async fn an_unknown_model_in_the_file_is_only_a_warning() {
    let s = Setup::new("[flags.models.ghost]\nenabled = false\n[flags.limits]\nmax_images = 7\n");
    let flags = s.start().await;
    assert_eq!(flags.limits_max_images(&ANYONE), 7);
    flags.set_models(vec![model("qwen3.5-4b"), model("ghost")]);
    flags.reload_file().await.unwrap();
    assert!(!flags.model_enabled("ghost", &ANYONE));
}

#[tokio::test]
async fn an_unknown_model_is_off_for_everyone() {
    let flags = Setup::new("").start().await;
    assert!(!flags.model_enabled("nope", &admin()));
    assert_eq!(flags.model_allowed_plans("nope", &admin()), [""; 0]);
    assert!(flags.model_enabled("qwen3.5-4b", &admin()));
}

/// Two replicas on one database, polling off: a write on one is live on the other through the
/// change feed alone.
#[tokio::test]
async fn a_change_on_one_replica_reaches_the_other_through_the_feed() {
    use manthan_flags::{FlagChangeFeed, LocalFlagChangeFeed};

    let s = Setup::new("");
    let (a, b) = (s.start().await, s.start().await);
    let feed: Arc<dyn FlagChangeFeed> = Arc::new(LocalFlagChangeFeed::new());
    a.connect_feed("a".to_owned(), feed.clone());
    b.connect_feed("b".to_owned(), feed.clone());
    let key = "auth.signup.mode";
    let before = b.evaluate(key, &EvalContext::default()).unwrap().value;
    s.set(key, json!("closed")).await;
    a.refresh().await.unwrap();
    assert_eq!(
        a.evaluate(key, &EvalContext::default()).unwrap().value,
        json!("closed")
    );
    let mut seen = false;
    for _ in 0..100 {
        if b.evaluate(key, &EvalContext::default()).unwrap().value == json!("closed") {
            seen = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(seen, "was {before}, never became closed");
    // A replica's own message does not make it reload again (nothing to assert but no loop).
    let mut own = feed.subscribe();
    b.refresh().await.unwrap();
    assert_eq!(own.recv().await.unwrap().origin, "b");
}
