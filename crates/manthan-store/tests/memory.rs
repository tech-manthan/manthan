//! Memory files on disk: layers, `@path` imports (cycles, depth, size, allowed roots) and
//! directory memory. Every test builds its own home and project in a temporary directory.

use std::path::{Path, PathBuf};

use manthan_store::{FsMemoryLoader, ManthanHome, MemoryFile, MemoryLoader, MemoryScope};

struct Fixture {
    _dir: tempfile::TempDir,
    home: ManthanHome,
    user_home: PathBuf,
    root: PathBuf,
    outside: PathBuf,
}

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let base = std::fs::canonicalize(dir.path()).unwrap();
    let user_home = base.join("user");
    let home = ManthanHome::new(user_home.join(".manthan"));
    let root = user_home.join("work").join("proj");
    let outside = base.join("outside");
    for d in [home.root(), &root, &outside] {
        std::fs::create_dir_all(d).unwrap();
    }
    Fixture {
        _dir: dir,
        home,
        user_home,
        root,
        outside,
    }
}

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

impl Fixture {
    fn loader(&self, depth: u32) -> FsMemoryLoader {
        FsMemoryLoader::new(self.home.clone(), depth).with_user_home(Some(self.user_home.clone()))
    }

    async fn project(&self, depth: u32) -> Vec<MemoryFile> {
        self.loader(depth).load(&self.root).await.unwrap()
    }
}

#[cfg(unix)] // only the symlink test uses it
fn only(files: &[MemoryFile]) -> &str {
    assert_eq!(files.len(), 1, "{files:#?}");
    &files[0].content
}

#[tokio::test]
async fn layers_load_in_order_and_missing_files_are_skipped() {
    let f = fixture();
    assert_eq!(f.project(5).await.len(), 0);

    write(&f.home.user_memory_file(), "user rules\n");
    write(&f.root.join("AGENTS.md"), "project rules\n");
    write(&f.root.join("CLAUDE.md"), "claude rules\n");
    let files = f.project(5).await;
    let got: Vec<_> = files
        .iter()
        .map(|m| (m.scope, m.path.clone(), m.content.as_str()))
        .collect();
    assert_eq!(
        got,
        [
            (MemoryScope::User, f.home.user_memory_file(), "user rules\n"),
            (
                MemoryScope::Project,
                f.root.join("AGENTS.md"),
                "project rules\n"
            ),
            (
                MemoryScope::Project,
                f.root.join("CLAUDE.md"),
                "claude rules\n"
            ),
        ]
    );
}

#[cfg(unix)]
#[tokio::test]
async fn claude_md_linked_to_agents_md_loads_once() {
    let f = fixture();
    write(&f.root.join("AGENTS.md"), "shared\n");
    std::os::unix::fs::symlink("AGENTS.md", f.root.join("CLAUDE.md")).unwrap();
    assert_eq!(only(&f.project(5).await), "shared\n");
}

#[tokio::test]
async fn claude_md_importing_agents_md_does_not_repeat_it() {
    let f = fixture();
    write(&f.root.join("AGENTS.md"), "shared\n");
    write(&f.root.join("CLAUDE.md"), "@AGENTS.md\n");
    let files = f.project(5).await;
    assert_eq!(files.len(), 2);
    assert!(
        files[1]
            .content
            .contains("@AGENTS.md not imported: already loaded"),
        "{}",
        files[1].content
    );
}

#[tokio::test]
async fn imports_expand_after_their_line_relative_to_the_importing_file() {
    let f = fixture();
    write(
        &f.root.join("AGENTS.md"),
        "Style: see @docs/style.md.\nend\n",
    );
    write(&f.root.join("docs/style.md"), "use tabs\n@more/naming.md\n");
    write(&f.root.join("docs/more/naming.md"), "snake_case\n");
    let content = f.project(5).await.remove(0).content;
    assert_eq!(
        content,
        "Style: see @docs/style.md.\n\
         <!-- @docs/style.md (imported) -->\n\
         use tabs\n\
         @more/naming.md\n\
         <!-- @more/naming.md (imported) -->\n\
         snake_case\n\
         <!-- end @more/naming.md -->\n\
         <!-- end @docs/style.md -->\n\
         end\n"
    );
}

#[tokio::test]
async fn import_cycles_are_cut_with_a_note() {
    let f = fixture();
    write(&f.root.join("AGENTS.md"), "@a.md\n");
    write(&f.root.join("a.md"), "A\n@b.md\n");
    write(&f.root.join("b.md"), "B\n@a.md\n@AGENTS.md\n");
    let content = f.project(10).await.remove(0).content;
    assert_eq!(content.matches("\nA\n").count(), 1, "{content}");
    assert_eq!(content.matches("\nB\n").count(), 1, "{content}");
    assert!(
        content.contains("@a.md not imported: import cycle"),
        "{content}"
    );
    assert!(
        content.contains("@AGENTS.md not imported: import cycle"),
        "{content}"
    );
}

#[tokio::test]
async fn diamond_imports_are_included_once() {
    let f = fixture();
    write(&f.root.join("AGENTS.md"), "@x.md\n@y.md\n");
    write(&f.root.join("x.md"), "@common.md\n");
    write(&f.root.join("y.md"), "@common.md\n");
    write(&f.root.join("common.md"), "COMMON\n");
    let content = f.project(5).await.remove(0).content;
    assert_eq!(content.matches("COMMON").count(), 1, "{content}");
    assert!(content.contains("@common.md not imported: already loaded above"));
}

#[tokio::test]
async fn depth_is_limited() {
    let f = fixture();
    write(&f.root.join("AGENTS.md"), "@d1.md\n");
    for n in 1..=4 {
        write(
            &f.root.join(format!("d{n}.md")),
            &format!("level {n}\n@d{}.md\n", n + 1),
        );
    }
    write(&f.root.join("d5.md"), "level 5\n");
    let content = f.project(2).await.remove(0).content;
    assert!(content.contains("level 2"));
    assert!(!content.contains("level 3"), "{content}");
    assert!(content.contains("@d3.md not imported: imports nested too deep"));
    let none = f.project(0).await.remove(0).content;
    assert!(none.contains("@d1.md not imported: imports nested too deep"));
}

#[tokio::test]
async fn size_is_limited() {
    let f = fixture();
    write(&f.root.join("AGENTS.md"), "@big.md\n");
    write(&f.root.join("big.md"), &"x".repeat(5000));
    let loader = f.loader(5).with_max_bytes(1000);
    let content = loader.load(&f.root).await.unwrap().remove(0).content;
    assert!(
        content.contains("@big.md not imported: size limit reached"),
        "{content}"
    );

    write(&f.root.join("AGENTS.md"), &"é".repeat(1000));
    let content = loader.load(&f.root).await.unwrap().remove(0).content;
    assert!(content.contains("cut at 1000 bytes"), "{content}");
    assert!(content.len() < 1200);
}

#[tokio::test]
async fn imports_outside_the_allowed_roots_are_refused_and_reported() {
    let f = fixture();
    write(&f.outside.join("secret.md"), "SECRET\n");
    write(&f.user_home.join("notes.md"), "NOTES\n");
    write(&f.home.credentials_file(), "{\"token\":\"TOKEN\"}\n");
    write(&f.home.root().join("shared.md"), "SHARED\n");
    let escape = format!(
        "@../../../outside/secret.md\n@{}\n",
        f.outside.join("secret.md").display()
    );
    write(
        &f.root.join("AGENTS.md"),
        &format!("{escape}@~/notes.md\n@~/.manthan/credentials.json\n"),
    );
    let project = f.project(5).await.remove(0).content;
    assert!(
        !project.contains("SECRET") && !project.contains("NOTES") && !project.contains("TOKEN"),
        "{project}"
    );
    assert_eq!(
        project
            .matches("not imported: outside the allowed directories")
            .count(),
        3,
        "{project}"
    );
    assert!(
        project.contains("@~/.manthan/credentials.json not imported: this file is never imported")
    );

    // User memory may reach the user's home and the Manthan home, never the credentials.
    write(
        &f.home.user_memory_file(),
        "@~/notes.md\n@shared.md\n@credentials.json\n@../../outside/secret.md\n",
    );
    let user = f.project(5).await.remove(0);
    assert_eq!(user.scope, MemoryScope::User);
    assert!(
        user.content.contains("NOTES") && user.content.contains("SHARED"),
        "{}",
        user.content
    );
    assert!(
        user.content
            .contains("@credentials.json not imported: this file is never imported")
    );
    assert!(!user.content.contains("TOKEN") && !user.content.contains("SECRET"));

    let no_home = f
        .loader(5)
        .with_user_home(None)
        .load(&f.root)
        .await
        .unwrap();
    assert!(
        no_home[0]
            .content
            .contains("@~/notes.md not imported: no home directory")
    );
}

#[cfg(unix)]
#[tokio::test]
async fn links_out_of_the_project_are_refused() {
    let f = fixture();
    write(&f.outside.join("secret.md"), "SECRET\n");
    std::os::unix::fs::symlink(f.outside.join("secret.md"), f.root.join("link.md")).unwrap();
    std::os::unix::fs::symlink(f.outside.join("secret.md"), f.root.join("CLAUDE.md")).unwrap();
    write(&f.root.join("AGENTS.md"), "@link.md\n");
    let files = f.project(5).await;
    assert_eq!(files.len(), 2);
    assert!(
        files[0]
            .content
            .contains("@link.md not imported: outside the allowed directories")
    );
    assert!(
        files[1]
            .content
            .contains("not read: it links to a file outside the project")
    );
    assert!(files.iter().all(|m| !m.content.contains("SECRET")));
}

#[tokio::test]
async fn code_mentions_and_missing_files() {
    let f = fixture();
    write(
        &f.root.join("AGENTS.md"),
        "Install `@types/node`.\nMail me@example.com or ping @alice.\n```\n@inside/fence.md\n```\n@docs\n",
    );
    std::fs::create_dir_all(f.root.join("docs")).unwrap();
    std::fs::create_dir_all(f.root.join("inside")).unwrap();
    write(&f.root.join("inside/fence.md"), "FENCED\n");
    let content = f.project(5).await.remove(0).content;
    assert!(!content.contains("FENCED"));
    assert_eq!(
        content.matches("not imported").count(),
        0,
        "@docs has no / or .: {content}"
    );
    let content = {
        write(
            &f.root.join("AGENTS.md"),
            "@missing.md\n@./docs\n@bin.dat\n",
        );
        write(&f.root.join("bin.dat"), "a\0b");
        f.project(5).await.remove(0).content
    };
    assert!(
        content.contains("@missing.md not imported: not found"),
        "{content}"
    );
    assert!(
        content.contains("@./docs not imported: not a file"),
        "{content}"
    );
    assert!(
        content.contains("@bin.dat not imported: binary file"),
        "{content}"
    );
}

#[tokio::test]
async fn directory_memory_loads_once_per_directory_outermost_first() {
    let f = fixture();
    write(&f.root.join("AGENTS.md"), "root\n");
    write(&f.root.join("crates/AGENTS.md"), "crates\n");
    write(
        &f.root.join("crates/a/src/AGENTS.md"),
        "a src @../notes.md\n",
    );
    write(&f.root.join("crates/a/notes.md"), "NOTES\n");
    let loader = f.loader(5);

    let deep = f.root.join("crates/a/src");
    let files = loader.load_directory(&f.root, &deep, &[]).await.unwrap();
    let paths: Vec<_> = files.iter().map(|m| m.path.clone()).collect();
    assert_eq!(
        paths,
        [
            f.root.join("crates/AGENTS.md"),
            f.root.join("crates/a/src/AGENTS.md")
        ]
    );
    assert!(files.iter().all(|m| m.scope == MemoryScope::Directory));
    assert!(files[1].content.contains("NOTES"));

    // Already loaded: nothing new. A file path or a path that does not exist yet works too.
    assert_eq!(
        loader
            .load_directory(&f.root, &deep, &paths)
            .await
            .unwrap()
            .len(),
        0
    );
    let new_file = f.root.join("crates/a/src/new/dir/file.rs");
    let again = loader
        .load_directory(&f.root, &new_file, &paths[..1])
        .await
        .unwrap();
    assert_eq!(
        again.iter().map(|m| m.path.clone()).collect::<Vec<_>>(),
        [paths[1].clone()]
    );
    let relative = loader
        .load_directory(&f.root, Path::new("crates/a/src/lib.rs"), &[])
        .await
        .unwrap();
    assert_eq!(relative.len(), 2);

    // The root itself and directories outside the project bring no directory memory.
    assert_eq!(
        loader
            .load_directory(&f.root, &f.root, &[])
            .await
            .unwrap()
            .len(),
        0
    );
    write(&f.outside.join("AGENTS.md"), "outside\n");
    assert_eq!(
        loader
            .load_directory(&f.root, &f.outside, &[])
            .await
            .unwrap()
            .len(),
        0
    );
    let sneaky = f.root.join("crates/../../../../outside");
    assert_eq!(
        loader
            .load_directory(&f.root, &sneaky, &[])
            .await
            .unwrap()
            .len(),
        0
    );
}

#[tokio::test]
async fn project_memory_never_imports_env_files_or_key_directories() {
    let f = fixture();
    write(&f.root.join(".env"), "API_KEY=SECRET1\n");
    write(&f.root.join("config/.env.local"), "API_KEY=SECRET2\n");
    write(&f.root.join(".ssh/id_ed25519"), "SECRET3\n");
    write(&f.root.join("docs/ok.md"), "FINE\n");
    write(
        &f.root.join("AGENTS.md"),
        "@.env\n@config/.env.local\n@.ssh/id_ed25519\n@docs/ok.md\n",
    );
    let project = f.project(5).await.remove(0).content;
    assert!(project.contains("FINE"), "{project}");
    assert!(!project.contains("SECRET"), "{project}");
    assert_eq!(
        project
            .matches("not imported: this file is never imported")
            .count(),
        3,
        "{project}"
    );
}

#[tokio::test]
async fn huge_memory_files_are_not_read_whole() {
    let f = fixture();
    // Sparse: 1 GiB on paper, nothing on disk. Reading it whole would take a gigabyte of RAM.
    for name in ["AGENTS.md", "big.md"] {
        let file = std::fs::File::create(f.root.join(name)).unwrap();
        file.set_len(1 << 30).unwrap();
    }
    std::fs::write(f.root.join("CLAUDE.md"), "@big.md\n").unwrap();
    let start = std::time::Instant::now();
    let files = f.project(5).await;
    assert!(
        start.elapsed() < std::time::Duration::from_secs(2),
        "{:?}",
        start.elapsed()
    );
    assert!(
        files[0].content.contains("binary file"),
        "{}",
        files[0].content
    );
    assert!(
        files[1].content.contains("@big.md not imported"),
        "{}",
        files[1].content
    );
}

#[tokio::test]
async fn manthan_md_is_read_beside_agents_md_at_every_level() {
    let f = fixture();
    write(&f.home.root().join("MANTHAN.md"), "user manthan\n");
    write(&f.root.join("AGENTS.md"), "project agents\n");
    write(&f.root.join("MANTHAN.md"), "project manthan\n");
    write(&f.root.join("CLAUDE.md"), "claude\n");
    let files = f.project(5).await;
    let got: Vec<_> = files
        .iter()
        .map(|m| (m.scope, m.content.as_str()))
        .collect();
    assert_eq!(
        got,
        [
            (MemoryScope::User, "user manthan\n"),
            (MemoryScope::Project, "project agents\n"),
            (MemoryScope::Project, "project manthan\n"),
            (MemoryScope::Project, "claude\n"),
        ]
    );

    // Directory memory: the nearest MANTHAN.md (and every one between the root and the file)
    // when a file below it is touched, once.
    write(&f.root.join("crates/MANTHAN.md"), "crates rules\n");
    write(&f.root.join("crates/core/AGENTS.md"), "core agents\n");
    write(&f.root.join("crates/core/MANTHAN.md"), "core manthan\n");
    write(&f.root.join("crates/core/src/lib.rs"), "fn main() {}\n");
    let loader = f.loader(5);
    let first = loader
        .load_directory(&f.root, &f.root.join("crates/core/src/lib.rs"), &[])
        .await
        .unwrap();
    let names: Vec<_> = first.iter().map(|m| m.content.as_str()).collect();
    assert_eq!(names, ["crates rules\n", "core agents\n", "core manthan\n"]);
    assert!(first.iter().all(|m| m.scope == MemoryScope::Directory));
    let already: Vec<PathBuf> = first.iter().map(|m| m.path.clone()).collect();
    let again = loader
        .load_directory(&f.root, &f.root.join("crates/core/src"), &already)
        .await
        .unwrap();
    assert!(again.is_empty(), "{again:#?}");
}

#[cfg(unix)]
#[tokio::test]
async fn a_directory_manthan_md_linking_outside_the_project_is_not_read() {
    let f = fixture();
    write(&f.outside.join("secret.md"), "outside text\n");
    std::fs::create_dir_all(f.root.join("sub")).unwrap();
    std::os::unix::fs::symlink(f.outside.join("secret.md"), f.root.join("sub/MANTHAN.md")).unwrap();
    let files = f
        .loader(5)
        .load_directory(&f.root, &f.root.join("sub"), &[])
        .await
        .unwrap();
    assert_eq!(files.len(), 1);
    assert!(!files[0].content.contains("outside text"), "{files:#?}");
    assert!(
        files[0]
            .content
            .contains("links to a file outside the project")
    );
}
