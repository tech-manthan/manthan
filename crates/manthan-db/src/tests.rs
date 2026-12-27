//! One suite, run on every implementation: the in-memory fakes, SQLite in memory, SQLite in a file
//! and (feature `pg-tests`) Postgres.

use manthan_config::{DatabaseConfig, Secret};

use crate::testing::MemoryDb;
use crate::{Database, Repos};

mod app_fakes;
mod chat;
mod concurrency;
mod connectors;
mod copy;
mod files;
mod leases;
mod orgs;
mod reports;
mod schema;
pub mod suite;
mod workers;

/// A migrated database and what has to be kept or removed with it.
struct Target {
    db: Database,
    dir: Option<tempfile::TempDir>,
    /// The server and the name of the database to drop.
    #[cfg(feature = "pg-tests")]
    created: Option<(sqlx::postgres::PgConnectOptions, String)>,
}

impl Target {
    async fn open(url: String, dir: Option<tempfile::TempDir>) -> Self {
        let config = DatabaseConfig {
            url: Secret::new(url),
            ..DatabaseConfig::default()
        };
        let db = Database::connect(&config).await.unwrap();
        db.migrate().await.unwrap();
        Self {
            db,
            dir,
            #[cfg(feature = "pg-tests")]
            created: None,
        }
    }

    async fn sqlite_memory() -> Self {
        Self::open("sqlite::memory:".to_owned(), None).await
    }

    async fn sqlite_file() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let url = format!("sqlite://{}?mode=rwc", dir.path().join("t.db").display());
        Self::open(url, Some(dir)).await
    }

    /// A new database on the server in `MANTHAN_TEST_POSTGRES_URL`.
    #[cfg(feature = "pg-tests")]
    async fn postgres() -> Self {
        let url = std::env::var("MANTHAN_TEST_POSTGRES_URL")
            .expect("feature pg-tests needs MANTHAN_TEST_POSTGRES_URL");
        let server: sqlx::postgres::PgConnectOptions = url.parse().unwrap();
        let name = format!("manthan_test_{}", uuid::Uuid::now_v7().simple());
        pg_admin(&server, format!("CREATE DATABASE {name}")).await;
        let url = sqlx::ConnectOptions::to_url_lossy(&server.clone().database(&name));
        Self {
            created: Some((server, name)),
            ..Self::open(url.to_string(), None).await
        }
    }

    async fn close(self) {
        self.db.close().await;
        drop(self.dir);
        #[cfg(feature = "pg-tests")]
        if let Some((server, name)) = self.created {
            pg_admin(&server, format!("DROP DATABASE {name}")).await;
        }
    }
}

#[cfg(feature = "pg-tests")]
async fn pg_admin(server: &sqlx::postgres::PgConnectOptions, sql: String) {
    use sqlx::Connection;
    let mut admin = sqlx::PgConnection::connect_with(server).await.unwrap();
    let sql = sqlx::AssertSqlSafe(sql);
    sqlx::raw_sql(sql).execute(&mut admin).await.unwrap();
    admin.close().await.unwrap();
}

/// Runs `$module::$name(Repos)` on every target.
macro_rules! suite {
    ($flavor:literal, $($module:ident::$name:ident),+ $(,)?) => {
        mod memory {
            $(#[tokio::test(flavor = $flavor)]
            async fn $name() {
                super::$module::$name(super::MemoryDb::repos()).await;
            })+
        }
        suite!(@sql sqlite_memory, $flavor, $($module::$name),+);
        suite!(@sql sqlite_file, $flavor, $($module::$name),+);
        #[cfg(feature = "pg-tests")]
        suite!(@sql postgres, $flavor, $($module::$name),+);
    };
    (@sql $target:ident, $flavor:literal, $($module:ident::$name:ident),+) => {
        mod $target {
            $(#[tokio::test(flavor = $flavor)]
            async fn $name() {
                let target = super::Target::$target().await;
                let repos: super::Repos = target.db.repos();
                super::$module::$name(repos).await;
                target.close().await;
            })+
        }
    };
}

suite!(
    "current_thread",
    suite::user_create_redeems_the_invite_or_changes_nothing,
    suite::invite_spend_counts_a_use_without_a_redemption,
    suite::email_is_unique_until_the_user_is_deleted,
    suite::credentials_of_deleted_or_disabled_user_do_not_resolve,
    suite::rotate_allows_one_child_and_copies_the_family_facts,
    suite::change_password_keeps_one_family,
    suite::anonymise_user_keeps_usage_history,
    suite::waitlist_decides_once_and_inserts_the_invite,
    suite::email_tokens_are_single_use_and_superseded,
    suite::device_codes_move_through_their_states,
    suite::models_and_aliases_share_one_namespace,
    suite::sync_config_upserts_by_name_and_drops_missing_models,
    suite::config_names_win_over_admin_aliases,
    suite::anonymise_leaves_rows_of_a_later_owner_alone,
    suite::actor_references_must_exist,
    suite::plans_are_seeded_and_protected,
    suite::pages_are_newest_first_and_prefixes_unique,
    suite::usage_aggregates_by_utc_day,
    suite::flag_overrides_return_the_previous_value,
    suite::anonymise_leaves_no_address_anywhere,
    suite::admin_user_search_with_sql_metacharacters_is_literal,
    suite::audit_retention_deletes_only_expired_entries,
    suite::audit_rows_round_trip_and_filter,
    suite::usage_batch_accepts_u32_max,
    suite::usage_events_round_trip_filter_and_group,
    suite::model_soft_delete_removes_aliases,
    suite::model_and_plan_patches_change_only_what_they_name,
    suite::email_normalization_is_engine_independent,
    suite::user_counts_and_filters,
    suite::invites_list_by_derived_status,
    suite::key_use_is_recorded,
    suite::flag_rules_round_trip,
    suite::refused_rows_are_told_apart,
    suite::password_rehash_is_a_compare_and_set,
    suite::session_create_checks_the_user_and_the_verified_hash,
    suite::a_family_is_found_by_its_first_row,
    suite::rotate_refuses_an_inactive_user,
    suite::api_key_guard_is_checked_with_the_insert,
    suite::the_last_active_admin_stays,
    suite::an_expired_device_code_is_not_consumed,
    suite::device_consume_refuses_a_revoked_approval,
    suite::downloads_move_once_to_a_finished_state,
    suite::unit_of_work_commits_writes_with_their_audit_rows,
    suite::unit_of_work_without_commit_changes_nothing,
    suite::revoke_all_counts_sessions_not_rotated_tokens,
    suite::families_of_lists_one_row_per_session,
    suite::erasure_removes_sign_in_methods_and_chat_memory,
    suite::identity_providers_keep_slugs_and_config_rows,
    suite::identities_link_by_subject_and_keep_a_way_in,
    suite::passkeys_count_up_and_keep_a_way_in,
    suite::totp_enrols_once_and_steps_only_forward,
    suite::sign_in_challenges_are_single_use_and_count_attempts,
    suite::the_account_theme_is_saved_and_erased_with_the_account,
    orgs::orgs_are_created_found_listed_and_updated,
    orgs::members_and_the_last_owner,
    orgs::external_ids_are_unique_in_an_org,
    orgs::teams_hold_only_members_of_their_org,
    orgs::removing_a_member_revokes_their_org_keys,
    orgs::scim_tokens_are_found_by_prefix_until_revoked,
    orgs::usage_events_carry_org_and_team,
    orgs::counted_refusals_add_to_every_total,
);

mod web_chat {
    use super::{MemoryDb, Repos, Target, chat};

    suite!(
        "current_thread",
        chat::chats_belong_to_their_owner_or_their_org,
        chat::messages_form_a_tree_and_finish_once,
        chat::lists_pin_first_page_and_search_literally,
        chat::projects_artifacts_shares_memory_and_settings,
    );
}

mod uploads {
    use super::{MemoryDb, Repos, Target, files};

    suite!(
        "current_thread",
        files::files_belong_to_their_owner,
        files::storage_keys_are_unique_and_expired_files_are_found,
    );
}

mod engines {
    use super::{MemoryDb, Repos, Target, workers};

    suite!(
        "current_thread",
        workers::workers_register_beat_and_go_down_when_silent,
        workers::stored_responses_belong_to_their_owner_and_expire,
    );
}

mod abuse {
    use super::{MemoryDb, Repos, Target, reports};

    suite!(
        "current_thread",
        reports::reports_are_capped_per_reporter_and_listed_newest_first,
        reports::deciding_a_report_is_once_with_its_audit_row_and_share_revocation,
        reports::report_subjects_name_the_owner_and_an_excerpt,
        reports::erasure_removes_the_reporter_and_their_words,
    );
}

mod mcp {
    use super::{MemoryDb, Repos, Target, connectors};

    suite!(
        "current_thread",
        connectors::connectors_keep_unique_names_and_their_audit_rows,
    );
}

mod concurrent {
    use super::{Target, concurrency};

    suite!(
        "multi_thread",
        concurrency::invite_concurrent_redemption_respects_max_uses,
        concurrency::refresh_rotation_creates_at_most_one_child,
        concurrency::revocation_also_reaches_a_token_being_rotated,
        concurrency::single_use_tokens_are_consumed_once,
        concurrency::waitlist_join_and_decide_race_safely,
        concurrency::model_names_and_aliases_never_collide,
        concurrency::admins_removing_each_other_leave_one,
        concurrency::the_key_limit_holds_under_a_race,
        concurrency::credentials_created_during_a_revocation_do_not_survive,
        concurrency::units_of_work_in_parallel_all_commit,
        concurrency::owners_removing_each_other_leave_one,
    );
    use super::{MemoryDb, Repos};
}

/// Tests that look at the tables themselves.
macro_rules! schema_tests {
    ($($name:ident),+ $(,)?) => {
        schema_tests!(@on sqlite_file, $($name),+);
        #[cfg(feature = "pg-tests")]
        schema_tests!(@on postgres, $($name),+);
    };
    (@on $target:ident, $($name:ident),+) => {
        mod $target {
            $(#[tokio::test]
            async fn $name() {
                let target = super::super::Target::$target().await;
                super::super::schema::$name(&target.db).await;
                target.close().await;
            })+
        }
    };
}

mod tables {
    schema_tests!(
        schema_rejects_out_of_range_values,
        user_with_usage_cannot_be_hard_deleted,
        totals_survive_a_restart,
        unreadable_flag_rows_are_reported_and_can_be_repaired,
        org_identity_and_chat_tables_keep_their_rules,
        the_chat_theme_moves_to_the_account,
    );
}
