use diesel::prelude::*;
use diesel_migrations::{FileBasedMigrations, MigrationHarness};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

diesel::table! {
    local_projects (id) {
        id -> Text,
        name -> Text,
        slug -> Text,
        github_owner -> Text,
        github_repo -> Text,
        github_sync_enabled -> Bool,
        baseline_branch -> Text,
        repo_path -> Text,
        run_command -> Nullable<Text>,
        paper_id -> Nullable<Text>,
        workspace_state_json -> Nullable<Jsonb>,
        icon_json -> Nullable<Jsonb>,
        settings_json -> Nullable<Jsonb>,
        proposal_id -> Nullable<Text>,
        created_at -> BigInt,
        updated_at -> BigInt,
    }
}

static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "orx-store-{tag}-{}-{}",
            std::process::id(),
            NEXT_TEMP.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[derive(Debug, PartialEq, Eq)]
struct ProjectRow {
    id: String,
    name: String,
    slug: String,
    repo_path: String,
    created_at: i64,
    updated_at: i64,
}

fn copy_migrations(root: &Path, name: &str, dirs: &[(&str, &str)]) -> PathBuf {
    let migrations = root.join(name);
    std::fs::create_dir_all(&migrations).unwrap();
    let source_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("migrations");
    for (from, to) in dirs {
        let from = source_root.join(from);
        let to = migrations.join(to);
        std::fs::create_dir_all(&to).unwrap();
        for file in ["up.sql", "down.sql"] {
            std::fs::copy(from.join(file), to.join(file)).unwrap();
        }
    }
    migrations
}

fn open_pre_promotion_slug_db(temp: &Path) -> SqliteConnection {
    let migrations = copy_migrations(
        temp,
        "migrations-before-0007",
        &[
            ("0001_store", "0001_store"),
            ("0002_chat_search", "0002_chat_search"),
            ("0003_model_limits", "0003_model_limits"),
            ("0004_chat_pause", "0004_chat_pause"),
            ("0005_turn_sessions", "0005_turn_sessions"),
            ("0006_chat_research", "0006_chat_research"),
        ],
    );
    let db = temp.join("store.db");
    let mut conn = store::connect(&db).unwrap();
    let source = FileBasedMigrations::from_path(migrations).unwrap();
    conn.run_pending_migrations(source).unwrap();
    conn
}

fn insert_project(
    conn: &mut SqliteConnection,
    id: &str,
    name: &str,
    slug: &str,
    repo_path: &str,
    timestamp: i64,
) {
    diesel::insert_into(local_projects::table)
        .values((
            local_projects::id.eq(id),
            local_projects::name.eq(name),
            local_projects::slug.eq(slug),
            local_projects::github_owner.eq(""),
            local_projects::github_repo.eq(""),
            local_projects::github_sync_enabled.eq(false),
            local_projects::baseline_branch.eq("main"),
            local_projects::repo_path.eq(repo_path),
            local_projects::created_at.eq(timestamp),
            local_projects::updated_at.eq(timestamp + 7),
        ))
        .execute(conn)
        .unwrap();
}

fn rows(conn: &mut SqliteConnection) -> Vec<ProjectRow> {
    local_projects::table
        .select((
            local_projects::id,
            local_projects::name,
            local_projects::slug,
            local_projects::repo_path,
            local_projects::created_at,
            local_projects::updated_at,
        ))
        .order(local_projects::id.asc())
        .load::<(String, String, String, String, i64, i64)>(conn)
        .unwrap()
        .into_iter()
        .map(
            |(id, name, slug, repo_path, created_at, updated_at)| ProjectRow {
                id,
                name,
                slug,
                repo_path,
                created_at,
                updated_at,
            },
        )
        .collect()
}

fn row<'a>(rows: &'a [ProjectRow], id: &str) -> &'a ProjectRow {
    rows.iter().find(|row| row.id == id).unwrap()
}

#[test]
fn promotion_slug_migration_repairs_only_promoted_rows_and_is_idempotent() {
    let temp = TempDir::new("promotion-slugs");
    let db = temp.0.join("store.db");
    let mut conn = open_pre_promotion_slug_db(&temp.0);

    let open_research = "11111111-aaaa-4bbb-8ccc-000000000001";
    let kopya = "22222222-bbbb-4ccc-8ddd-000000000002";
    let scratch = "33333333-cccc-4ddd-8eee-000000000003";
    let existing = "44444444-dddd-4eee-8fff-000000000004";
    let kopya_second = "55555555-eeee-4fff-8aaa-000000000005";
    let scratch_folder = "66666666-ffff-4aaa-8bbb-000000000006";
    let unnamed = "77777777-aaaa-4bbb-8ccc-000000000007";

    insert_project(
        &mut conn,
        open_research,
        "OpenResearch",
        "scratch-12029b72",
        "/home/subu/OpenResearch",
        1_700_000_000_000,
    );
    insert_project(
        &mut conn,
        kopya,
        "Kopya Makale",
        "scratch-c3cae614",
        "/home/subu/OpenResearch/Kopya Makale",
        1_700_000_000_100,
    );
    insert_project(
        &mut conn,
        scratch,
        "No project",
        "scratch-33333333",
        "/home/subu/.local/share/openresearch/scratch/33333333-cccc-4ddd-8eee-000000000003",
        1_700_000_000_200,
    );
    insert_project(
        &mut conn,
        existing,
        "Existing",
        "kopya-makale",
        "/home/subu/existing",
        1_700_000_000_300,
    );
    insert_project(
        &mut conn,
        kopya_second,
        "Kopya Makale",
        "scratch-55555555",
        "/home/subu/second",
        1_700_000_000_400,
    );
    insert_project(
        &mut conn,
        scratch_folder,
        "Scratch Folder Project",
        "scratch-66666666",
        "/home/subu/scratch/My Paper",
        1_700_000_000_500,
    );
    insert_project(
        &mut conn,
        unnamed,
        "!!!",
        "scratch-77777777",
        "/home/subu/unnamed",
        1_700_000_000_600,
    );
    let before = rows(&mut conn);

    store::migrate(&mut conn, &db).unwrap();
    let after = rows(&mut conn);

    assert_eq!(row(&after, open_research).slug, "openresearch");
    assert_eq!(row(&after, kopya).slug, "kopya-makale-2");
    assert_eq!(row(&after, kopya_second).slug, "kopya-makale-3");
    assert_eq!(row(&after, scratch_folder).slug, "scratch-folder-project");
    assert_eq!(row(&after, unnamed).slug, "experiment");
    assert_eq!(row(&after, existing).slug, "kopya-makale");
    assert_eq!(row(&after, scratch).slug, "scratch-33333333");

    for id in [
        open_research,
        kopya,
        scratch,
        existing,
        kopya_second,
        scratch_folder,
        unnamed,
    ] {
        let before = row(&before, id);
        let after = row(&after, id);
        assert_eq!(after.name, before.name, "{id} name changed");
        assert_eq!(after.repo_path, before.repo_path, "{id} repo_path changed");
        assert_eq!(
            after.created_at, before.created_at,
            "{id} created_at changed"
        );
        assert_eq!(
            after.updated_at, before.updated_at,
            "{id} updated_at changed"
        );
    }
    assert_eq!(after.last().unwrap().id, unnamed);

    // Diesel skips an applied migration, and re-running the SQL under a new
    // version leaves every row unchanged as well.
    store::migrate(&mut conn, &db).unwrap();
    assert_eq!(rows(&mut conn), after);
    let migrations = copy_migrations(
        &temp.0,
        "migrations-rerun-0007",
        &[("0007_promotion_slugs", "0099_promotion_slugs")],
    );
    let source = FileBasedMigrations::from_path(migrations).unwrap();
    conn.run_pending_migrations(source).unwrap();
    assert_eq!(rows(&mut conn), after);
}
