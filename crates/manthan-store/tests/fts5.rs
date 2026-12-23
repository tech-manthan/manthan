//! The bundled SQLite that sqlx links has FTS5, which session search needs.

use sqlx::Connection;

#[tokio::test]
async fn bundled_sqlite_has_fts5() {
    let mut conn = sqlx::SqliteConnection::connect("sqlite::memory:")
        .await
        .expect("open in-memory SQLite");
    sqlx::query("CREATE VIRTUAL TABLE t USING fts5(body)")
        .execute(&mut conn)
        .await
        .expect("FTS5 available");
    sqlx::query("INSERT INTO t(body) VALUES ('fix the failing test')")
        .execute(&mut conn)
        .await
        .expect("insert");
    let (n,): (i64,) = sqlx::query_as("SELECT count(*) FROM t WHERE t MATCH 'failing'")
        .fetch_one(&mut conn)
        .await
        .expect("match");
    assert_eq!(n, 1);
}
