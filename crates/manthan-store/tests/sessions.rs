//! Session index and transcripts on disk: round trips, resume, fork, search, crash safety,
//! concurrent appends and file permissions. Every test uses its own temporary home.

use std::path::PathBuf;
use std::sync::Arc;

use manthan_agent_protocol::{
    Checkpoint, CheckpointId, ForkPoint, Item, ItemId, ItemKind, ModelRef, PermissionMode,
    RewindScope, Thread, ThreadId, TurnId, TurnStatus, UnixMillis, Usage, UserContent,
};
use manthan_store::{
    CheckpointRecord, JsonlTranscriptStore, ManthanHome, NewSession, ProjectKey, SessionFilter,
    SessionPatch, SessionStore, SqliteSessionStore, StoreError, TranscriptEntry, TranscriptStore,
    visible_items,
};
use pretty_assertions::assert_eq;

struct Fixture {
    _dir: tempfile::TempDir,
    home: ManthanHome,
    project_root: PathBuf,
    sessions: SqliteSessionStore,
    transcripts: JsonlTranscriptStore,
}

async fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let home = ManthanHome::new(dir.path().join("home"));
    let project_root = dir.path().join("proj");
    std::fs::create_dir(&project_root).unwrap();
    let transcripts = JsonlTranscriptStore::new(home.clone()).with_sync(false);
    let sessions = SqliteSessionStore::open(&home)
        .await
        .unwrap()
        .with_transcripts(transcripts.clone());
    Fixture {
        _dir: dir,
        home,
        project_root,
        sessions,
        transcripts,
    }
}

fn model() -> ModelRef {
    ModelRef {
        provider: "test".into(),
        model: "tiny".into(),
    }
}

impl Fixture {
    fn new_session(&self, id: ThreadId, at: i64) -> NewSession {
        NewSession {
            id,
            project: ProjectKey::for_root(&self.project_root),
            project_root: self.project_root.clone(),
            cwd: self.project_root.join("src"),
            model: model(),
            mode: PermissionMode::Default,
            created_at: UnixMillis(at),
        }
    }

    fn header(&self, id: ThreadId) -> TranscriptEntry {
        TranscriptEntry::Thread {
            thread: Thread {
                id,
                created_at: UnixMillis(1),
                updated_at: UnixMillis(1),
                project_root: self.project_root.clone(),
                cwd: self.project_root.clone(),
                title: None,
                model: model(),
                mode: PermissionMode::Default,
                forked_from: None,
            },
        }
    }

    /// Creates a session with a header and one turn per text: a user message and a reply.
    async fn session_with_turns(&self, at: i64, turns: &[(&str, &str)]) -> (ThreadId, Vec<Item>) {
        let id = ThreadId::new_v7();
        self.sessions
            .create(self.new_session(id, at))
            .await
            .unwrap();
        self.transcripts
            .append(id, &[self.header(id)])
            .await
            .unwrap();
        let mut items = Vec::new();
        for (user, reply) in turns {
            let turn = TurnId::new_v7();
            let pair = [user_item(turn, user), assistant_item(turn, reply)];
            let mut entries = vec![TranscriptEntry::TurnStarted {
                turn_id: turn,
                model: model(),
                at: UnixMillis(at),
            }];
            entries.extend(
                pair.iter()
                    .cloned()
                    .map(|item| TranscriptEntry::Item { item }),
            );
            entries.push(TranscriptEntry::TurnCompleted {
                turn_id: turn,
                status: TurnStatus::Completed,
                usage: usage(10, 5),
                error: None,
                context: None,
                at: UnixMillis(at),
            });
            self.transcripts.append(id, &entries).await.unwrap();
            self.sessions.index(id, &pair).await.unwrap();
            items.extend(pair);
        }
        (id, items)
    }
}

fn usage(input: u64, output: u64) -> Usage {
    Usage {
        input_tokens: input,
        output_tokens: output,
        ..Usage::default()
    }
}

fn user_item(turn: TurnId, text: &str) -> Item {
    Item {
        id: ItemId::new_v7(),
        turn_id: turn,
        created_at: UnixMillis(2),
        kind: ItemKind::UserMessage {
            content: vec![UserContent::Text { text: text.into() }],
        },
    }
}

fn assistant_item(turn: TurnId, text: &str) -> Item {
    Item {
        id: ItemId::new_v7(),
        turn_id: turn,
        created_at: UnixMillis(3),
        kind: ItemKind::AssistantText { text: text.into() },
    }
}

fn items_of(entries: &[TranscriptEntry]) -> Vec<Item> {
    entries
        .iter()
        .filter_map(|e| match e {
            TranscriptEntry::Item { item } => Some(item.clone()),
            _ => None,
        })
        .collect()
}

fn all(limit: u32) -> SessionFilter {
    SessionFilter {
        limit,
        ..SessionFilter::default()
    }
}

#[tokio::test]
async fn session_rows_round_trip_and_update() {
    let f = fixture().await;
    let id = ThreadId::new_v7();
    let created = f.sessions.create(f.new_session(id, 100)).await.unwrap();
    assert_eq!(created.updated_at, UnixMillis(100));
    assert_eq!(f.sessions.get(id).await.unwrap(), Some(created.clone()));

    let patched = f
        .sessions
        .update(
            id,
            SessionPatch {
                title: Some("fix the parser".into()),
                model: Some(ModelRef {
                    provider: "other".into(),
                    model: "m2".into(),
                }),
                mode: Some(PermissionMode::AcceptEdits),
                updated_at: Some(UnixMillis(200)),
                add_turns: 2,
                add_usage: Some(Usage {
                    input_tokens: 7,
                    output_tokens: 3,
                    cache_read_tokens: 2,
                    cache_write_tokens: 1,
                }),
            },
        )
        .await
        .unwrap();
    let again = f
        .sessions
        .update(
            id,
            SessionPatch {
                add_turns: 1,
                add_usage: Some(usage(1, 1)),
                ..SessionPatch::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(patched.title.as_deref(), Some("fix the parser"));
    assert_eq!(
        again.title.as_deref(),
        Some("fix the parser"),
        "None leaves it"
    );
    assert_eq!(again.mode, PermissionMode::AcceptEdits);
    assert_eq!(again.model.model, "m2");
    assert_eq!(again.turn_count, 3);
    assert_eq!(again.usage.input_tokens, 8);
    assert_eq!(again.usage.cache_read_tokens, 2);
    assert_eq!(again.updated_at, UnixMillis(200));
    assert_eq!(f.sessions.get(id).await.unwrap(), Some(again));

    let missing = ThreadId::new_v7();
    assert!(f.sessions.get(missing).await.unwrap().is_none());
    assert!(matches!(
        f.sessions.update(missing, SessionPatch::default()).await,
        Err(StoreError::NotFound(m)) if m == missing
    ));
    assert!(
        f.sessions.create(f.new_session(id, 1)).await.is_err(),
        "duplicate id"
    );
}

#[tokio::test]
async fn list_is_newest_first_with_filters_and_paging() {
    let f = fixture().await;
    let mut ids = Vec::new();
    for at in [10, 30, 20] {
        let id = ThreadId::new_v7();
        f.sessions.create(f.new_session(id, at)).await.unwrap();
        ids.push((at, id));
    }
    let other = ThreadId::new_v7();
    let mut new = f.new_session(other, 40);
    new.project = ProjectKey("elsewhere-00000000".into());
    f.sessions.create(new).await.unwrap();

    let times = |rows: Vec<manthan_store::SessionMeta>| {
        rows.into_iter().map(|m| m.updated_at.0).collect::<Vec<_>>()
    };
    assert_eq!(
        times(f.sessions.list(all(0)).await.unwrap()),
        [40, 30, 20, 10]
    );
    assert_eq!(times(f.sessions.list(all(2)).await.unwrap()), [40, 30]);
    let project = SessionFilter {
        project: Some(ProjectKey::for_root(&f.project_root)),
        updated_before: Some(UnixMillis(30)),
        limit: 10,
    };
    assert_eq!(times(f.sessions.list(project).await.unwrap()), [20, 10]);
}

#[tokio::test]
async fn transcripts_round_trip_and_resume_in_a_new_process() {
    let f = fixture().await;
    let (id, items) = f
        .session_with_turns(5, &[("hello", "hi there"), ("read main.rs", "done")])
        .await;
    let loaded = f.transcripts.load(id).await.unwrap();
    assert_eq!(loaded.first(), Some(&f.header(id)));
    assert_eq!(loaded.len(), 1 + 2 * 4);
    assert_eq!(items_of(&loaded), items);

    // A second store (another process) finds the file and keeps appending to it.
    let other = JsonlTranscriptStore::new(f.home.clone());
    assert_eq!(other.load(id).await.unwrap(), loaded);
    let mode = TranscriptEntry::ModeChanged {
        mode: PermissionMode::Plan,
        at: UnixMillis(9),
    };
    other.append(id, std::slice::from_ref(&mode)).await.unwrap();
    let path = other.path_of(id).await.unwrap().unwrap();
    assert_eq!(
        path,
        f.home
            .transcript_file(&ProjectKey::for_root(&f.project_root), id)
    );
    assert_eq!(f.transcripts.load(id).await.unwrap().last(), Some(&mode));

    let unknown = ThreadId::new_v7();
    assert!(matches!(
        f.transcripts.load(unknown).await,
        Err(StoreError::NotFound(_))
    ));
    assert!(
        matches!(
            f.transcripts
                .append(unknown, std::slice::from_ref(&mode))
                .await,
            Err(StoreError::NotFound(_))
        ),
        "a new transcript must start with its header"
    );
    assert!(
        f.transcripts
            .append(unknown, &[f.header(id)])
            .await
            .is_err(),
        "a header for another thread"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn database_transcripts_and_directories_are_owner_only() {
    use std::os::unix::fs::PermissionsExt as _;
    use std::path::Path;
    let f = fixture().await;
    let (id, _) = f.session_with_turns(1, &[("a", "b")]).await;
    let transcript = f.transcripts.path_of(id).await.unwrap().unwrap();
    let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
    let mut checked = vec![
        f.home.root().to_owned(),
        f.home.database_file(),
        transcript.clone(),
    ];
    checked.extend(transcript.ancestors().skip(1).take(3).map(Path::to_owned));
    for suffix in ["-wal", "-shm"] {
        let file = PathBuf::from(format!("{}{suffix}", f.home.database_file().display()));
        if file.exists() {
            checked.push(file);
        }
    }
    for path in &checked {
        assert!(
            manthan_os::fs::is_private(path).unwrap(),
            "{}: {:o}",
            path.display(),
            mode(path)
        );
    }
    assert_eq!(mode(&f.home.database_file()), 0o600);
    assert_eq!(mode(&transcript), 0o600);
}

/// A transcript's file, for writing to it behind the store's back.
async fn file_of(f: &Fixture, id: ThreadId) -> PathBuf {
    f.transcripts.path_of(id).await.unwrap().unwrap()
}

#[tokio::test]
async fn a_torn_last_line_is_skipped_and_repaired_before_the_next_append() {
    let f = fixture().await;
    let (id, items) = f.session_with_turns(1, &[("a", "b")]).await;
    let path = file_of(&f, id).await;
    let mut torn = std::fs::read(&path).unwrap();
    let whole = torn.len();
    torn.extend_from_slice(br#"{"type":"item","item":{"id":"item_01"#);
    std::fs::write(&path, &torn).unwrap();

    // Resume works: the torn line is skipped.
    let fresh = JsonlTranscriptStore::new(f.home.clone());
    let loaded = fresh.load(id).await.unwrap();
    assert_eq!(items_of(&loaded), items);

    // The next append (by a new process) cuts the fragment off first.
    let next = assistant_item(TurnId::new_v7(), "after the crash");
    fresh
        .append(id, &[TranscriptEntry::Item { item: next.clone() }])
        .await
        .unwrap();
    let reloaded = JsonlTranscriptStore::new(f.home.clone())
        .load(id)
        .await
        .unwrap();
    assert_eq!(items_of(&reloaded), [items, vec![next]].concat());
    let content = std::fs::read(&path).unwrap();
    assert!(content.starts_with(&torn[..whole]));
    assert!(content.ends_with(b"\n"));
}

#[tokio::test]
async fn a_whole_last_line_without_its_newline_is_kept() {
    let f = fixture().await;
    let (id, items) = f.session_with_turns(1, &[("a", "b")]).await;
    let path = file_of(&f, id).await;
    let mut content = std::fs::read(&path).unwrap();
    assert_eq!(content.pop(), Some(b'\n'));
    std::fs::write(&path, &content).unwrap();

    let fresh = JsonlTranscriptStore::new(f.home.clone());
    assert_eq!(fresh.load(id).await.unwrap().len(), 5);
    let next = assistant_item(TurnId::new_v7(), "more");
    fresh
        .append(id, &[TranscriptEntry::Item { item: next.clone() }])
        .await
        .unwrap();
    let loaded = fresh.load(id).await.unwrap();
    assert_eq!(items_of(&loaded), [items, vec![next]].concat());
}

#[tokio::test]
async fn a_bad_line_in_the_middle_is_an_error() {
    let f = fixture().await;
    let (id, _) = f.session_with_turns(1, &[("a", "b")]).await;
    let path = file_of(&f, id).await;
    let content = std::fs::read_to_string(&path).unwrap();
    let mut lines: Vec<&str> = content.lines().collect();
    lines.insert(2, "{not json");
    std::fs::write(&path, lines.join("\n") + "\n").unwrap();
    let err = JsonlTranscriptStore::new(f.home.clone())
        .load(id)
        .await
        .unwrap_err();
    assert!(
        matches!(&err, StoreError::Corrupt { what, .. } if what.ends_with("line 3")),
        "{err}"
    );
}

#[tokio::test]
async fn concurrent_appends_never_interleave() {
    const TASKS: usize = 16;
    const BATCHES: usize = 25;
    let f = fixture().await;
    let id = ThreadId::new_v7();
    f.transcripts.append(id, &[f.header(id)]).await.unwrap();
    // Half the tasks share the fixture's store, half use their own (like other processes).
    let long = "x".repeat(3000);
    let mut handles = Vec::new();
    for task in 0..TASKS {
        let store = if task % 2 == 0 {
            f.transcripts.clone()
        } else {
            JsonlTranscriptStore::new(f.home.clone()).with_sync(false)
        };
        let long = long.clone();
        handles.push(tokio::spawn(async move {
            for batch in 0..BATCHES {
                let turn = TurnId::new_v7();
                let entries = [
                    TranscriptEntry::Item {
                        item: user_item(turn, &format!("{task}/{batch} {long}")),
                    },
                    TranscriptEntry::Item {
                        item: assistant_item(turn, &format!("{task}/{batch}")),
                    },
                ];
                store.append(id, &entries).await.unwrap();
            }
        }));
    }
    for handle in handles {
        handle.await.unwrap();
    }
    let loaded = f.transcripts.load(id).await.unwrap();
    let items = items_of(&loaded);
    assert_eq!(items.len(), TASKS * BATCHES * 2);
    // Each batch's two entries stay next to each other.
    for pair in items.chunks(2) {
        assert_eq!(pair[0].turn_id, pair[1].turn_id);
    }
}

#[tokio::test]
async fn fork_copies_through_the_item_and_is_independent() {
    let f = fixture().await;
    let (source, items) = f
        .session_with_turns(
            10,
            &[("first question", "first answer"), ("second", "reply")],
        )
        .await;
    f.sessions
        .update(
            source,
            SessionPatch {
                title: Some("forked one".into()),
                add_turns: 2,
                ..SessionPatch::default()
            },
        )
        .await
        .unwrap();
    let point = ForkPoint {
        thread_id: source,
        through_item: Some(items[1].id),
    };
    let fork_id = ThreadId::new_v7();
    let meta = f
        .sessions
        .fork(point.clone(), fork_id, UnixMillis(50))
        .await
        .unwrap();
    assert_eq!(meta.id, fork_id);
    assert_eq!(meta.forked_from, Some(point.clone()));
    assert_eq!(meta.title.as_deref(), Some("forked one"));
    // One turn started; its turn_completed (and usage) lies after the fork point.
    assert_eq!((meta.turn_count, meta.usage), (1, Usage::default()));
    assert_eq!(meta.created_at, UnixMillis(50));
    assert_eq!(f.sessions.get(fork_id).await.unwrap(), Some(meta));

    let forked = f.transcripts.load(fork_id).await.unwrap();
    let TranscriptEntry::Thread { thread } = &forked[0] else {
        panic!("header first");
    };
    assert_eq!(thread.id, fork_id);
    assert_eq!(thread.forked_from, Some(point));
    assert_eq!(items_of(&forked), items[..2]);
    assert_eq!(
        forked.len(),
        1 + 3,
        "header, turn_started, two items; cut before turn_completed"
    );

    // Appends to either side stay on that side.
    let on_fork = assistant_item(TurnId::new_v7(), "only in the fork");
    f.transcripts
        .append(
            fork_id,
            &[TranscriptEntry::Item {
                item: on_fork.clone(),
            }],
        )
        .await
        .unwrap();
    let on_source = assistant_item(TurnId::new_v7(), "only in the source");
    f.transcripts
        .append(
            source,
            &[TranscriptEntry::Item {
                item: on_source.clone(),
            }],
        )
        .await
        .unwrap();
    let source_items = items_of(&f.transcripts.load(source).await.unwrap());
    let fork_items = items_of(&f.transcripts.load(fork_id).await.unwrap());
    assert_eq!(source_items, [items.clone(), vec![on_source]].concat());
    assert_eq!(fork_items, [items[..2].to_vec(), vec![on_fork]].concat());

    // The copied items are searchable in the fork too; later ones only in the source.
    let hits = f.sessions.search("first", all(0)).await.unwrap();
    let mut sessions: Vec<_> = hits.iter().map(|h| h.session.id).collect();
    sessions.sort();
    sessions.dedup();
    assert_eq!(sessions.len(), 2);
    let second = f.sessions.search("second", all(0)).await.unwrap();
    assert_eq!(
        second.iter().map(|h| h.session.id).collect::<Vec<_>>(),
        [source]
    );
}

#[tokio::test]
async fn fork_of_a_whole_thread_and_bad_fork_points() {
    let f = fixture().await;
    let (source, items) = f.session_with_turns(1, &[("a", "b"), ("c", "d")]).await;
    let whole = ThreadId::new_v7();
    let meta = f
        .sessions
        .fork(
            ForkPoint {
                thread_id: source,
                through_item: None,
            },
            whole,
            UnixMillis(2),
        )
        .await
        .unwrap();
    assert_eq!(meta.turn_count, 2);
    assert_eq!(items_of(&f.transcripts.load(whole).await.unwrap()), items);

    let unknown_item = ForkPoint {
        thread_id: source,
        through_item: Some(ItemId::new_v7()),
    };
    assert!(matches!(
        f.sessions
            .fork(unknown_item, ThreadId::new_v7(), UnixMillis(3))
            .await,
        Err(StoreError::Corrupt { .. })
    ));
    let unknown_thread = ForkPoint {
        thread_id: ThreadId::new_v7(),
        through_item: None,
    };
    assert!(matches!(
        f.sessions
            .fork(unknown_thread, ThreadId::new_v7(), UnixMillis(3))
            .await,
        Err(StoreError::NotFound(_))
    ));

    // A session without a transcript yet forks into a header-only transcript.
    let empty = ThreadId::new_v7();
    f.sessions.create(f.new_session(empty, 1)).await.unwrap();
    let fork = ThreadId::new_v7();
    f.sessions
        .fork(
            ForkPoint {
                thread_id: empty,
                through_item: None,
            },
            fork,
            UnixMillis(4),
        )
        .await
        .unwrap();
    assert_eq!(f.transcripts.load(fork).await.unwrap().len(), 1);
}

#[tokio::test]
async fn search_ranks_filters_and_tolerates_any_input() {
    let f = fixture().await;
    let (weak, _) = f
        .session_with_turns(100, &[("the parser is slow", "I will look at the build")])
        .await;
    let (strong, strong_items) = f
        .session_with_turns(
            50,
            &[(
                "parser parser parser fails",
                "the parser crashes on the parser input",
            )],
        )
        .await;
    let (_unrelated, _) = f.session_with_turns(200, &[("weather", "sunny")]).await;

    let hits = f.sessions.search("parser", all(0)).await.unwrap();
    assert_eq!(hits.len(), 3);
    assert_eq!(
        hits[0].session.id, strong,
        "more matches rank first, though older"
    );
    assert_eq!(hits[0].item_id, strong_items[0].id);
    assert!(
        hits[0].snippet.contains("**parser**"),
        "{}",
        hits[0].snippet
    );
    assert_eq!(hits[2].session.id, weak);

    // All words must match; stemming finds "fails" for "failing".
    let both = f.sessions.search("parser failing", all(0)).await.unwrap();
    assert_eq!(
        both.iter().map(|h| h.item_id).collect::<Vec<_>>(),
        [strong_items[0].id]
    );

    assert_eq!(f.sessions.search("parser", all(1)).await.unwrap().len(), 1);
    let before = SessionFilter {
        updated_before: Some(UnixMillis(60)),
        ..all(0)
    };
    assert!(
        f.sessions
            .search("parser", before)
            .await
            .unwrap()
            .iter()
            .all(|h| h.session.id == strong)
    );
    let other_project = SessionFilter {
        project: Some(ProjectKey("nothing-00000000".into())),
        ..all(0)
    };
    assert_eq!(
        f.sessions
            .search("parser", other_project)
            .await
            .unwrap()
            .len(),
        0
    );

    for odd in [
        "",
        "   ",
        "\"",
        "parser OR",
        "NEAR(",
        "a*b -c",
        "col:umn",
        "'; DROP TABLE sessions; --",
    ] {
        f.sessions.search(odd, all(0)).await.unwrap();
    }
    assert_eq!(f.sessions.list(all(0)).await.unwrap().len(), 3);
}

#[tokio::test]
async fn indexing_is_idempotent_and_skips_non_text_items() {
    let f = fixture().await;
    let (id, items) = f.session_with_turns(1, &[("unique-word here", "ok")]).await;
    f.sessions.index(id, &items).await.unwrap();
    f.sessions.index(id, &items).await.unwrap();
    assert_eq!(
        f.sessions
            .search("unique-word", all(0))
            .await
            .unwrap()
            .len(),
        1
    );

    let reasoning = Item {
        id: ItemId::new_v7(),
        turn_id: items[0].turn_id,
        created_at: UnixMillis(1),
        kind: ItemKind::Reasoning {
            text: "secretthought".into(),
            signature: None,
        },
    };
    f.sessions.index(id, &[reasoning]).await.unwrap();
    assert_eq!(
        f.sessions
            .search("secretthought", all(0))
            .await
            .unwrap()
            .len(),
        0
    );
    assert!(matches!(
        f.sessions.index(ThreadId::new_v7(), &items).await,
        Err(StoreError::NotFound(_))
    ));
}

#[tokio::test]
async fn the_database_reopens_with_its_data() {
    let f = fixture().await;
    let (id, _) = f.session_with_turns(1, &[("persisted text", "ok")]).await;
    f.sessions.close().await;
    let reopened = Arc::new(SqliteSessionStore::open(&f.home).await.unwrap());
    assert!(reopened.get(id).await.unwrap().is_some());
    assert_eq!(reopened.search("persisted", all(0)).await.unwrap().len(), 1);
}

#[tokio::test]
async fn a_torn_tail_left_by_another_writer_is_repaired_by_a_store_that_already_appended() {
    let f = fixture().await;
    let (id, items) = f.session_with_turns(1, &[("a", "b")]).await;
    let path = file_of(&f, id).await;
    // Another process (or a failed write of this one) leaves half a line behind.
    let mut file = std::fs::OpenOptions::new()
        .append(true)
        .open(&path)
        .unwrap();
    std::io::Write::write_all(&mut file, br#"{"type":"item","item":{"id":"item_01"#).unwrap();
    drop(file);

    let next = assistant_item(TurnId::new_v7(), "after the other writer");
    f.transcripts
        .append(id, &[TranscriptEntry::Item { item: next.clone() }])
        .await
        .unwrap();
    let loaded = JsonlTranscriptStore::new(f.home.clone())
        .load(id)
        .await
        .unwrap();
    assert_eq!(items_of(&loaded), [items, vec![next]].concat());
}

#[tokio::test]
async fn appends_wait_for_another_processs_lock_on_the_transcript() {
    let f = fixture().await;
    let (id, _) = f.session_with_turns(1, &[("a", "b")]).await;
    let path = file_of(&f, id).await;
    let other = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&path)
        .unwrap();
    other.lock().unwrap();

    let store = f.transcripts.clone();
    let item = assistant_item(TurnId::new_v7(), "waits");
    let append =
        tokio::spawn(async move { store.append(id, &[TranscriptEntry::Item { item }]).await });
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    assert!(!append.is_finished(), "the append ignored the lock");
    other.unlock().unwrap();
    append.await.unwrap().unwrap();
    assert_eq!(f.transcripts.load(id).await.unwrap().len(), 6);
}

#[tokio::test]
async fn a_second_thread_header_is_refused() {
    let f = fixture().await;
    let (id, _) = f.session_with_turns(1, &[("a", "b")]).await;
    let err = f.transcripts.append(id, &[f.header(id)]).await.unwrap_err();
    assert!(matches!(err, StoreError::Corrupt { .. }), "{err}");
    let fresh = ThreadId::new_v7();
    let err = f
        .transcripts
        .append(fresh, &[f.header(fresh), f.header(fresh)])
        .await
        .unwrap_err();
    assert!(matches!(err, StoreError::Corrupt { .. }), "{err}");
    // A batch without a header cannot start a transcript.
    let item = assistant_item(TurnId::new_v7(), "x");
    let err = f
        .transcripts
        .append(fresh, &[TranscriptEntry::Item { item }])
        .await
        .unwrap_err();
    assert!(matches!(err, StoreError::NotFound(_)), "{err}");
    assert_eq!(f.transcripts.load(id).await.unwrap().len(), 5);
}

#[tokio::test]
async fn a_torn_line_longer_than_the_scan_chunk_is_cut_whole() {
    let f = fixture().await;
    let (id, items) = f.session_with_turns(1, &[("a", "b")]).await;
    let path = file_of(&f, id).await;
    let whole = std::fs::read(&path).unwrap();
    let mut torn = whole.clone();
    torn.extend_from_slice(br#"{"type":"item","item":{"text":""#);
    torn.extend(std::iter::repeat_n(b'x', 300 * 1024));
    std::fs::write(&path, &torn).unwrap();
    let next = assistant_item(TurnId::new_v7(), "next");
    let fresh = JsonlTranscriptStore::new(f.home.clone());
    fresh
        .append(id, &[TranscriptEntry::Item { item: next.clone() }])
        .await
        .unwrap();
    assert_eq!(
        items_of(&fresh.load(id).await.unwrap()),
        [items, vec![next]].concat()
    );
    assert!(std::fs::read(&path).unwrap().starts_with(&whole));
}

#[tokio::test]
async fn processes_opening_a_new_database_at_once_all_succeed() {
    for _ in 0..5 {
        let dir = tempfile::tempdir().unwrap();
        let home = ManthanHome::new(dir.path().join("home"));
        let opens: Vec<_> = (0..8)
            .map(|_| {
                let home = home.clone();
                tokio::spawn(async move { SqliteSessionStore::open(&home).await.map(|_| ()) })
            })
            .collect();
        for open in opens {
            open.await.unwrap().unwrap();
        }
    }
}

#[tokio::test]
async fn search_for_punctuation_only_finds_nothing() {
    let f = fixture().await;
    f.session_with_turns(1, &[("a - b", "c ... d")]).await;
    for odd in ["-", "...", "* * *", "\u{0}", "\"\"", "😀"] {
        assert!(
            f.sessions.search(odd, all(0)).await.unwrap().is_empty(),
            "{odd:?}"
        );
    }
}

fn checkpoint(turn: TurnId, through: ItemId, at: i64, files: &[&str]) -> CheckpointRecord {
    CheckpointRecord {
        checkpoint: Checkpoint {
            id: CheckpointId::new_v7(),
            turn_id: turn,
            created_at: UnixMillis(at),
            through_item: through,
            files: files.iter().map(PathBuf::from).collect(),
        },
        commit: (!files.is_empty()).then(|| "0123abcd".repeat(5)),
    }
}

#[tokio::test]
async fn checkpoints_are_indexed_per_session_oldest_first_and_dropped() {
    let f = fixture().await;
    let id = ThreadId::new_v7();
    f.sessions.create(f.new_session(id, 10)).await.unwrap();
    assert_eq!(f.sessions.checkpoints(id).await.unwrap(), Vec::new());
    let turn = TurnId::new_v7();
    let item = ItemId::new_v7();
    let a = checkpoint(turn, item, 20, &["src/a.rs", "docs/b c.md"]);
    let b = checkpoint(turn, item, 30, &[]);
    let c = checkpoint(turn, item, 40, &["x"]);
    for r in [&b, &a, &c] {
        f.sessions.record_checkpoint(id, r).await.unwrap();
    }
    assert_eq!(
        f.sessions.checkpoints(id).await.unwrap(),
        vec![a.clone(), b.clone(), c.clone()]
    );
    // Recording one again replaces it.
    let mut a2 = a.clone();
    a2.commit = Some("ff".repeat(20));
    f.sessions.record_checkpoint(id, &a2).await.unwrap();
    assert_eq!(f.sessions.checkpoints(id).await.unwrap()[0], a2);

    f.sessions
        .drop_checkpoints(id, &[b.checkpoint.id, c.checkpoint.id])
        .await
        .unwrap();
    assert_eq!(f.sessions.checkpoints(id).await.unwrap(), vec![a2]);
    f.sessions.drop_checkpoints(id, &[]).await.unwrap();

    // Another session's list is its own; an unknown session cannot get one.
    let other = ThreadId::new_v7();
    assert_eq!(f.sessions.checkpoints(other).await.unwrap(), Vec::new());
    assert!(matches!(
        f.sessions.record_checkpoint(other, &b).await,
        Err(StoreError::NotFound(_))
    ));

    // They survive a reopen of the database.
    let again = SqliteSessionStore::open(&f.home).await.unwrap();
    assert_eq!(again.checkpoints(id).await.unwrap().len(), 1);
}

#[tokio::test]
async fn embeddings_are_cached_by_model_and_digest() {
    let f = fixture().await;
    assert_eq!(f.sessions.cached_embedding("m", "d1").await.unwrap(), None);
    let v = vec![0.25_f32, -1.5, 3.0, f32::MIN_POSITIVE];
    f.sessions
        .cache_embedding("m", "d1", &v, UnixMillis(5))
        .await
        .unwrap();
    assert_eq!(
        f.sessions.cached_embedding("m", "d1").await.unwrap(),
        Some(v.clone())
    );
    assert_eq!(
        f.sessions.cached_embedding("other", "d1").await.unwrap(),
        None
    );
    f.sessions
        .cache_embedding("m", "d1", &[1.0], UnixMillis(6))
        .await
        .unwrap();
    assert_eq!(
        f.sessions.cached_embedding("m", "d1").await.unwrap(),
        Some(vec![1.0])
    );
}

#[test]
fn visible_items_apply_conversation_rewinds_only() {
    let turn = TurnId::new_v7();
    let items: Vec<Item> = (0..5).map(|n| user_item(turn, &format!("m{n}"))).collect();
    let mut entries: Vec<TranscriptEntry> = items[..3]
        .iter()
        .map(|i| TranscriptEntry::Item { item: i.clone() })
        .collect();
    let rewound = |scope, through: &Item| TranscriptEntry::Rewound {
        checkpoint_id: CheckpointId::new_v7(),
        scope,
        through_item: through.id,
        at: UnixMillis(9),
    };
    // A files-only rewind leaves the conversation alone.
    entries.push(rewound(RewindScope::Files, &items[0]));
    assert_eq!(visible_items(&entries).len(), 3);
    entries.push(rewound(RewindScope::Both, &items[1]));
    entries.push(TranscriptEntry::Item {
        item: items[3].clone(),
    });
    entries.push(rewound(RewindScope::Conversation, &items[3]));
    entries.push(TranscriptEntry::Item {
        item: items[4].clone(),
    });
    let ids: Vec<ItemId> = visible_items(&entries).iter().map(|i| i.id).collect();
    assert_eq!(
        ids,
        vec![items[0].id, items[1].id, items[3].id, items[4].id]
    );
    // A rewind to an item that is not there changes nothing.
    entries.push(rewound(RewindScope::Both, &user_item(turn, "gone")));
    assert_eq!(visible_items(&entries).len(), 4);
}

#[test]
fn visible_items_keep_nothing_after_a_rewind_before_the_first_turn() {
    let turn = TurnId::new_v7();
    let first = user_item(turn, "first");
    let later = user_item(turn, "after the rewind");
    let rewind = |scope| TranscriptEntry::Rewound {
        checkpoint_id: CheckpointId::new_v7(),
        scope,
        through_item: manthan_agent_protocol::checkpoint::no_item_kept(),
        at: UnixMillis(9),
    };
    let mut entries = vec![TranscriptEntry::Item {
        item: first.clone(),
    }];
    // A files-only rewind before the first turn keeps the conversation.
    entries.push(rewind(RewindScope::Files));
    assert_eq!(visible_items(&entries).len(), 1);
    entries.push(rewind(RewindScope::Conversation));
    assert_eq!(visible_items(&entries).len(), 0);
    entries.push(TranscriptEntry::Item {
        item: later.clone(),
    });
    entries.push(rewind(RewindScope::Both));
    entries.push(TranscriptEntry::Item {
        item: later.clone(),
    });
    let ids: Vec<ItemId> = visible_items(&entries).iter().map(|i| i.id).collect();
    assert_eq!(ids, vec![later.id]);
}

#[tokio::test]
async fn new_transcript_entries_round_trip() {
    let f = fixture().await;
    let id = ThreadId::new_v7();
    let turn = TurnId::new_v7();
    let item = user_item(turn, "hi");
    let entries = vec![
        f.header(id),
        TranscriptEntry::Item { item: item.clone() },
        TranscriptEntry::Checkpoint {
            checkpoint: checkpoint(turn, item.id, 3, &["a.txt"]).checkpoint,
            commit: Some("ab".repeat(20)),
        },
        TranscriptEntry::Checkpoint {
            checkpoint: checkpoint(turn, item.id, 4, &[]).checkpoint,
            commit: None,
        },
        TranscriptEntry::Rewound {
            checkpoint_id: CheckpointId::new_v7(),
            scope: RewindScope::Both,
            through_item: item.id,
            at: UnixMillis(5),
        },
        TranscriptEntry::TitleChanged {
            title: "Fix the parser".into(),
            at: UnixMillis(6),
        },
    ];
    f.transcripts.append(id, &entries).await.unwrap();
    assert_eq!(f.transcripts.load(id).await.unwrap(), entries);
}
