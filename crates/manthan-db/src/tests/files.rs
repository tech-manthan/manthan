//! What every [`crate::FileRepo`] must do, on the fake, SQLite and Postgres.

use pretty_assertions::assert_eq;
use uuid::Uuid;

use super::suite::{FIRST, T0, at, user};
use crate::files::{FilePurpose, FileRow, FileStatus};
use crate::{PageReq, RepoError, Repos};

fn row(user_id: Uuid, purpose: FilePurpose, bytes: u64, expires: Option<i64>) -> FileRow {
    let id = Uuid::now_v7();
    FileRow {
        id,
        user_id,
        org_id: None,
        purpose,
        filename: "notes.txt".to_owned(),
        media_type: "text/plain".to_owned(),
        bytes,
        sha256: "a".repeat(64),
        storage_key: id.to_string(),
        status: FileStatus::Uploaded,
        created_at: T0,
        expires_at: expires.map(at),
    }
}

pub async fn files_belong_to_their_owner(r: Repos) {
    let (ann, bob) = (
        user(&r, "ann@example.com").await,
        user(&r, "bob@example.com").await,
    );
    let a = r
        .files
        .create(row(ann, FilePurpose::UserData, 10, None))
        .await
        .unwrap();
    let b = r
        .files
        .create(row(ann, FilePurpose::Vision, 20, None))
        .await
        .unwrap();
    let c = r
        .files
        .create(row(bob, FilePurpose::Audio, 300, None))
        .await
        .unwrap();
    assert_eq!(r.files.get(ann, a.id).await.unwrap(), a);
    assert_eq!(r.files.get(bob, a.id).await, Err(RepoError::NotFound));
    assert_eq!(r.files.delete(bob, a.id).await, Err(RepoError::NotFound));

    let all = r.files.list(ann, None, FIRST).await.unwrap();
    assert_eq!(all.items, vec![b.clone(), a.clone()], "newest first");
    let vision = r
        .files
        .list(ann, Some(FilePurpose::Vision), FIRST)
        .await
        .unwrap();
    assert_eq!(vision.items, vec![b.clone()]);
    let one = PageReq {
        limit: 1,
        after: None,
    };
    let first = r.files.list(ann, None, one).await.unwrap();
    assert!(first.has_more);
    let next = PageReq {
        limit: 1,
        after: Some(first.items[0].id),
    };
    assert_eq!(
        r.files.list(ann, None, next).await.unwrap().items,
        vec![a.clone()]
    );

    assert_eq!(r.files.bytes_used(ann).await.unwrap(), 30);
    assert_eq!(r.files.bytes_used(bob).await.unwrap(), 300);
    assert_eq!(r.files.bytes_used(Uuid::now_v7()).await.unwrap(), 0);

    r.files
        .set_status(b.id, FileStatus::Processed)
        .await
        .unwrap();
    assert_eq!(
        r.files.get(ann, b.id).await.unwrap().status,
        FileStatus::Processed
    );
    assert_eq!(
        r.files.set_status(Uuid::now_v7(), FileStatus::Error).await,
        Err(RepoError::NotFound)
    );

    assert_eq!(r.files.delete(ann, a.id).await.unwrap(), a);
    assert_eq!(r.files.get(ann, a.id).await, Err(RepoError::NotFound));
    assert_eq!(r.files.bytes_used(ann).await.unwrap(), 20);
    assert_eq!(r.files.get(bob, c.id).await.unwrap(), c);
}

pub async fn storage_keys_are_unique_and_expired_files_are_found(r: Repos) {
    let ann = user(&r, "ann@example.com").await;
    let first = r
        .files
        .create(row(ann, FilePurpose::Chat, 1, Some(50)))
        .await
        .unwrap();
    let mut clash = row(ann, FilePurpose::Chat, 1, None);
    clash.storage_key.clone_from(&first.storage_key);
    assert_eq!(
        r.files.create(clash).await,
        Err(RepoError::Conflict("storage_key"))
    );

    let later = r
        .files
        .create(row(ann, FilePurpose::Chat, 1, Some(10)))
        .await
        .unwrap();
    r.files
        .create(row(ann, FilePurpose::Chat, 1, Some(500)))
        .await
        .unwrap();
    r.files
        .create(row(ann, FilePurpose::Chat, 1, None))
        .await
        .unwrap();
    let due = r.files.expired(at(100), 10).await.unwrap();
    assert_eq!(due, vec![later.clone(), first], "soonest first");
    assert_eq!(r.files.expired(at(100), 1).await.unwrap(), vec![later]);
    assert_eq!(r.files.expired(at(5), 10).await.unwrap(), Vec::new());
}
