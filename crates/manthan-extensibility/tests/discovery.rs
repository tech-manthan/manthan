//! Finding skills, commands, agents and output styles in project, user and plugin folders.

#![allow(
    clippy::too_many_lines,
    clippy::assert_is_empty,
    clippy::needless_pass_by_value,
    clippy::map_unwrap_or
)]

use std::path::Path;

use manthan_extensibility::commands::{self, Segment};
use manthan_extensibility::plugins::PluginManifest;
use manthan_extensibility::{ExtensionError, Places, PluginDir, Source, agents, skills, styles};
use pretty_assertions::assert_eq;

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn skill(dir: &Path, name: &str, description: &str) {
    write(
        &dir.join(name).join("SKILL.md"),
        &format!("---\nname: {name}\ndescription: {description}\n---\nBody of {name}.\n"),
    );
}

struct Tree {
    _tmp: tempfile::TempDir,
    places: Places,
}

fn tree() -> Tree {
    let tmp = tempfile::tempdir().unwrap();
    let project = tmp.path().join("project/.manthan");
    let user = tmp.path().join("home/.manthan");
    let plugin = tmp.path().join("plugin");
    skill(
        &project.join("skills"),
        "pdf-forms",
        "Fill PDF forms (project).",
    );
    skill(&user.join("skills"), "pdf-forms", "Fill PDF forms (user).");
    skill(&user.join("skills"), "changelog", "Write the changelog.");
    write(
        &user.join("skills/broken/SKILL.md"),
        "---\nname: broken\n---\nno description\n",
    );
    write(&user.join("skills/not-a-skill/README.md"), "ignored");
    skill(&plugin.join("skills"), "lint-check", "Run the linters.");
    skill(&plugin.join("extra-skills"), "deploy", "Deploy it.");
    write(
        &plugin.join(".manthan-plugin/plugin.json"),
        r#"{"name": "kit", "skills": ["./extra-skills"], "commands": ["../outside"]}"#,
    );

    write(
        &project.join("commands/review.md"),
        "---\ndescription: Review changes\n---\nReview $ARGUMENTS\n",
    );
    write(
        &project.join("commands/frontend/build.md"),
        "Build the frontend.\n",
    );
    write(&user.join("commands/review.md"), "user review\n");
    write(&user.join("commands/standup.md"), "Write my standup\n");
    write(&user.join("commands/bad name.md"), "x\n");
    write(&user.join("commands/broken.md"), "---\nnope: 1\n---\nx\n");
    write(
        &plugin.join("commands/greet.md"),
        "---\nargument-hint: <name>\n---\nSay hi to $1\n",
    );

    write(
        &project.join("agents/explorer.md"),
        "---\nname: explorer\ndescription: Searches.\ntools: read, grep\n---\nYou search.\n",
    );
    write(
        &plugin.join("agents/reviewer.md"),
        "---\nname: reviewer\ndescription: Reviews.\n---\nYou review.\n",
    );

    write(
        &project.join("output-styles/pirate.md"),
        "---\ndescription: Talks like a pirate\n---\nAnswer like a pirate.\n",
    );
    write(
        &user.join("output-styles/concise.md"),
        "---\nname: concise\n---\nNot the built-in.\n",
    );
    write(&plugin.join("output-styles/terse.md"), "Be terse.\n");
    write(
        &user.join("output-styles/empty.md"),
        "---\nname: empty\n---\n\n",
    );

    let plugin = PluginDir {
        id: "kit@acme".to_owned(),
        root: plugin.clone(),
        manifest: PluginManifest::load(&plugin).unwrap(),
    };
    Tree {
        places: Places {
            project: Some(project),
            user: Some(user),
            plugins: vec![plugin],
        },
        _tmp: tmp,
    }
}

#[test]
fn skills_in_precedence_order_with_errors_next_to_them() {
    let t = tree();
    let found = skills::discover(&t.places);
    let names: Vec<String> = found
        .items
        .iter()
        .map(skills::Skill::qualified_name)
        .collect();
    assert_eq!(
        names,
        ["pdf-forms", "changelog", "kit:lint-check", "kit:deploy"]
    );
    assert_eq!(found.items[0].source, Source::Project);
    assert_eq!(found.items[0].meta.description, "Fill PDF forms (project).");
    assert_eq!(found.errors.len(), 1);
    assert!(
        matches!(&found.errors[0], ExtensionError::Invalid { path, .. } if path.ends_with("broken/SKILL.md"))
    );
    assert_eq!(found.items[0].load_body().unwrap(), "Body of pdf-forms.");

    let listing = skills::listing(&found.items, 2, 10);
    assert!(listing.contains("- pdf-forms: Fill PDF f…"), "{listing}");
    assert!(listing.contains("- changelog: Write the …"), "{listing}");
    assert!(!listing.contains("lint-check"));
    assert!(listing.contains("2 more skills are not listed"));
    assert_eq!(skills::listing(&[], 50, 100), "");
}

#[test]
fn commands_with_namespaces_shadowing_and_plugins() {
    let t = tree();
    let found = commands::discover(&t.places);
    let names: Vec<(String, Option<String>)> = found
        .items
        .iter()
        .map(|c| (c.qualified_name(), c.namespace.clone()))
        .collect();
    assert_eq!(
        names,
        [
            ("build".to_owned(), Some("frontend".to_owned())),
            ("review".to_owned(), None),
            ("standup".to_owned(), None),
            ("kit:greet".to_owned(), None),
        ]
    );
    let review = &found.items[1];
    assert_eq!(review.source, Source::Project);
    assert_eq!(review.about(), "Review changes");
    assert_eq!(found.items[0].about(), "Build the frontend.");
    assert_eq!(found.items[3].expand("Ada Lovelace"), "Say hi to Ada\n");
    assert_eq!(
        found.items[2].expand("today"),
        "Write my standup\n\nARGUMENTS: today"
    );
    // The bad name and the bad front matter are errors; the manifest path outside the plugin
    // is ignored.
    assert_eq!(found.errors.len(), 2, "{:?}", found.errors);
}

#[test]
fn shell_lines_and_mentions() {
    let text = "Status:\n!`git status --short`\n  !`echo hi`  \nnot !`this`\n!``\nend";
    assert_eq!(
        commands::shell_lines(text),
        vec![
            (1, "git status --short".to_owned()),
            (2, "echo hi".to_owned())
        ]
    );
    let replaced = commands::replace_lines(text, &[(1, "M a.rs".to_owned())]);
    assert!(replaced.starts_with("Status:\nM a.rs\n"));
    assert_eq!(
        commands::segments("Read @src/main.rs, then mail a@b.org about @docs/x.md."),
        vec![
            Segment::Text("Read ".into()),
            Segment::Mention("src/main.rs".into()),
            Segment::Text(", then mail a@b.org about ".into()),
            Segment::Mention("docs/x.md".into()),
            Segment::Text(".".into()),
        ]
    );
    assert_eq!(
        commands::segments("@ alone"),
        vec![Segment::Text("@ alone".into())]
    );
    assert_eq!(commands::segments("@a"), vec![Segment::Mention("a".into())]);
}

#[test]
fn agents_and_output_styles() {
    let t = tree();
    let found = agents::discover(&t.places);
    let names: Vec<String> = found
        .items
        .iter()
        .map(agents::AgentDefinition::qualified_name)
        .collect();
    assert_eq!(names, ["explorer", "kit:reviewer"]);
    assert_eq!(
        found.items[0].meta.tools.as_ref().unwrap().names(),
        ["read", "grep"]
    );

    let found = styles::discover(&t.places);
    let names: Vec<&str> = found.items.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(
        names,
        ["default", "concise", "explanatory", "pirate", "kit:terse"]
    );
    assert_eq!(found.errors.len(), 1, "{:?}", found.errors);
    let concise = styles::find(&found.items, "CONCISE").unwrap();
    assert_eq!(concise.source, Source::Builtin);
    assert!(concise.prompt.contains("concise"));
    assert_eq!(styles::find(&found.items, "default").unwrap().prompt, "");
    assert_eq!(
        styles::find(&found.items, "pirate").unwrap().description,
        "Talks like a pirate"
    );
    assert!(styles::find(&found.items, "nope").is_none());
}

#[test]
fn missing_folders_are_empty() {
    let places = Places {
        project: Some("/definitely/not/here/.manthan".into()),
        user: None,
        plugins: Vec::new(),
    };
    assert!(skills::discover(&places).items.is_empty());
    assert!(commands::discover(&places).errors.is_empty());
    assert_eq!(styles::discover(&places).items.len(), 3);
}
