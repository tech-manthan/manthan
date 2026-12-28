//! Properties of the merge, over random layers.

#![allow(clippy::assert_is_empty, clippy::too_many_lines)]

use std::collections::BTreeMap;

use manthan_agent_protocol::{HookEventName, PermissionMode};
use manthan_settings::{
    HookHandler, HookMatcher, Layers, MergeOptions, SandboxNetworkSettings, SandboxSettings,
    SettingsFile, SettingsSource, is_policy,
};
use proptest::prelude::*;

const RULES: [&str; 6] = [
    "Bash",
    "Bash(ls:*)",
    "Read(./x)",
    "Edit(src/**)",
    "WebFetch(domain:a.example)",
    "mcp__t__x",
];
const MODES: [PermissionMode; 5] = PermissionMode::ALL;
const HOSTS: [&str; 4] = ["a.example", "b.example", "c.example", "d.example"];

fn source() -> impl Strategy<Value = SettingsSource> {
    prop::sample::select(SettingsSource::ALL.to_vec())
}

fn rules() -> impl Strategy<Value = Vec<String>> {
    prop::collection::vec(prop::sample::select(RULES.to_vec()), 0..4)
        .prop_map(|v| v.into_iter().map(str::to_owned).collect())
}

fn hosts() -> impl Strategy<Value = Vec<String>> {
    prop::collection::vec(prop::sample::select(HOSTS.to_vec()), 0..3)
        .prop_map(|v| v.into_iter().map(str::to_owned).collect())
}

fn file() -> impl Strategy<Value = SettingsFile> {
    (
        (rules(), rules(), rules()),
        prop::option::of(prop::sample::select(MODES.to_vec())),
        prop::option::of(prop::sample::select(vec!["a/m", "b/m"])),
        (any::<bool>(), any::<bool>(), any::<bool>(), any::<bool>()),
        (hosts(), hosts(), prop::option::of(any::<bool>())),
        prop::option::of(any::<bool>()),
    )
        .prop_map(
            |(
                (allow, ask, deny),
                mode,
                model,
                (hook, off, lock_rules, lock_hooks),
                (allowed, denied, enabled),
                bypass,
            )| {
                let mut f = SettingsFile::default();
                f.permissions.allow = allow;
                f.permissions.ask = ask;
                f.permissions.deny = deny;
                f.permissions.default_mode = mode;
                f.permissions.disable_bypass_mode = bypass;
                f.model = model.map(str::to_owned);
                if hook {
                    f.hooks.insert(
                        HookEventName::PreToolUse,
                        vec![HookMatcher {
                            matcher: None,
                            hooks: vec![HookHandler::Command {
                                command: "check".into(),
                                timeout: None,
                            }],
                        }],
                    );
                }
                f.disable_all_hooks = off.then_some(true);
                f.allow_managed_permission_rules_only = lock_rules.then_some(true);
                f.allow_managed_hooks_only = lock_hooks.then_some(true);
                f.sandbox = Some(SandboxSettings {
                    enabled,
                    network: Some(SandboxNetworkSettings {
                        allowed_domains: allowed,
                        denied_domains: denied,
                        allow_local_binding: None,
                    }),
                    ..SandboxSettings::default()
                });
                f
            },
        )
}

/// Layers with distinct sources (a repeated source depends on push order by design).
fn layer_set() -> impl Strategy<Value = Vec<(SettingsSource, SettingsFile)>> {
    prop::collection::btree_map(source(), file(), 0..7)
        .prop_map(|m: BTreeMap<SettingsSource, SettingsFile>| m.into_iter().collect())
}

fn build(list: &[(SettingsSource, SettingsFile)]) -> Layers {
    let mut l = Layers::new();
    for (s, f) in list {
        l.push(*s, f.clone());
    }
    l
}

/// What a source may contribute to rule lists after filtering, ignoring locks.
fn may_add_rules(source: SettingsSource, trusted: bool) -> bool {
    source != SettingsSource::Plugin && (trusted || !source.is_project())
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(400))]

    #[test]
    fn push_order_does_not_matter(list in layer_set(), seed in any::<u64>(), trusted in any::<bool>()) {
        let mut shuffled = list.clone();
        // A cheap deterministic shuffle.
        let n = shuffled.len();
        for i in (1..n).rev() {
            let j = usize::try_from(seed.rotate_left(u32::try_from(i).unwrap()) % (i as u64 + 1)).unwrap();
            shuffled.swap(i, j);
        }
        let opts = MergeOptions { project_trusted: trusted };
        prop_assert_eq!(build(&list).merge_with(opts), build(&shuffled).merge_with(opts));
    }

    #[test]
    fn scalars_come_from_the_highest_layer_allowed_to_set_them(list in layer_set()) {
        let m = build(&list).merge();
        let want = list
            .iter()
            .filter(|(s, _)| *s != SettingsSource::Plugin)
            .find_map(|(s, f)| f.model.clone().map(|v| (v, *s)));
        prop_assert_eq!(m.model.map(|s| (s.value, s.source)), want);
        let want_mode = list
            .iter()
            .filter(|(s, _)| *s != SettingsSource::Plugin)
            .find_map(|(s, f)| f.permissions.default_mode.map(|v| (v, *s)));
        prop_assert_eq!(m.default_mode.map(|s| (s.value, s.source)), want_mode);
    }

    #[test]
    fn every_rule_appears_once_with_its_highest_source(list in layer_set(), trusted in any::<bool>()) {
        let m = build(&list).merge_with(MergeOptions { project_trusted: trusted });
        let locked = list.iter().any(|(s, f)| is_policy(*s) && f.allow_managed_permission_rules_only == Some(true));
        for (merged, pick) in [
            (&m.allow, 0usize),
            (&m.ask, 1),
            (&m.deny, 2),
        ] {
            let mut seen = std::collections::BTreeSet::new();
            for r in merged {
                prop_assert!(seen.insert(r.value.clone()), "duplicate {}", r.value);
            }
            for (s, f) in &list {
                let wrote = match pick { 0 => &f.permissions.allow, 1 => &f.permissions.ask, _ => &f.permissions.deny };
                let may = may_add_rules(*s, trusted || pick != 0) && (!locked || is_policy(*s));
                for rule in wrote {
                    let found = merged.iter().find(|r| &r.value == rule);
                    if may {
                        let found = found.expect("rule present");
                        prop_assert!(found.source <= *s, "{} from {:?} kept as {:?}", rule, s, found.source);
                    }
                }
            }
            for r in merged {
                prop_assert!(may_add_rules(r.source, trusted || pick != 0));
                prop_assert!(!locked || is_policy(r.source));
            }
        }
    }

    #[test]
    fn distrust_never_loosens(list in layer_set()) {
        let l = build(&list);
        let on = l.merge();
        let off = l.merge_with(MergeOptions { project_trusted: false });
        // Allow rules only shrink, deny and ask rules stay.
        for r in &off.allow {
            prop_assert!(on.allow.iter().any(|x| x.value == r.value));
        }
        for r in &on.deny {
            prop_assert!(off.deny.iter().any(|x| x.value == r.value));
        }
        for r in &on.ask {
            prop_assert!(off.ask.iter().any(|x| x.value == r.value));
        }
        prop_assert!(off.allow.iter().all(|r| !r.source.is_project()));
        prop_assert!(off.model.as_ref().is_none_or(|m| !m.source.is_project()));
        if let Some(m) = &off.default_mode && m.source.is_project() {
            prop_assert!(matches!(m.value, PermissionMode::Plan | PermissionMode::Default));
        }
        for list in off.hooks.values() {
            prop_assert!(list.iter().all(|h| !h.source.is_project()));
        }
    }

    #[test]
    fn hooks_respect_disable_all_and_locks(list in layer_set()) {
        let m = build(&list).merge();
        let locked = list.iter().any(|(s, f)| is_policy(*s) && f.allow_managed_hooks_only == Some(true));
        let disabled_from = list
            .iter()
            .find(|(s, f)| *s != SettingsSource::Plugin && f.disable_all_hooks == Some(true))
            .map(|(s, _)| *s);
        prop_assert_eq!(m.hooks_disabled_by, disabled_from);
        for hooks in m.hooks.values() {
            for h in hooks {
                if let Some(d) = disabled_from {
                    prop_assert!(h.source < d);
                }
                prop_assert!(!locked || is_policy(h.source));
            }
        }
    }

    #[test]
    fn a_denied_host_is_never_allowed(list in layer_set(), trusted in any::<bool>()) {
        let s = build(&list).merge_with(MergeOptions { project_trusted: trusted }).effective_sandbox();
        for d in &s.denied_domains {
            prop_assert!(s.allowed_domains.iter().all(|a| a.value != d.value));
        }
        // Every host a layer denies is denied (deny lists tighten, so even untrusted ones count).
        for (src, f) in &list {
            if *src == SettingsSource::Plugin { continue; }
            for host in f.sandbox.iter().flat_map(|x| x.network.iter()).flat_map(|n| n.denied_domains.iter()) {
                prop_assert!(s.denied_domains.iter().any(|d| &d.value == host));
            }
        }
    }

    #[test]
    fn bypass_is_disabled_only_by_policy_or_the_user(list in layer_set()) {
        let m = build(&list).merge();
        if let Some(src) = m.bypass_disabled_by() {
            prop_assert!(is_policy(src) || src == SettingsSource::User);
        }
    }
}
