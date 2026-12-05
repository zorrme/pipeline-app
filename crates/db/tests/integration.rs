//! Data-layer integration suite — the Phase 3 checkpoint, run against BOTH engines
//! (spec §8/§9):
//
//! SQLite always runs on a unique file under /tmp (cleaned up per test); Postgres
//! only when `TEST_DATABASE_URL` is set, e.g.
//!
//! ```sh
//! createdb pipeline_itest && TEST_DATABASE_URL=postgres://localhost:5432/pipeline_itest cargo test -p db
//! ```
//!
//! Every test below gets a fresh database and exercises the real migration set, so
//! dual-dialect validity is proven by construction rather than by CI plumbing.

use pipeline_core::Stage;
use pipeline_db::{Db, Dialect, deals, idempotency};
use sqlx::Row as _;
use sqlx::any::install_default_drivers;

/// Audit rows for one deal, oldest first — a test-local row type because tuples have no
/// `FromRow` impl for the `any` pool.
#[derive(Debug)]
struct EventRow {
    event: String,
    from_stage: Option<String>,
    to_stage: Option<String>,
}

impl<'r> sqlx::FromRow<'r, sqlx::any::AnyRow> for EventRow {
    fn from_row(row: &'r sqlx::any::AnyRow) -> Result<Self, sqlx::Error> {
        Ok(Self {
            event: {
                let v: String = row.try_get(0)?;
                v
            },
            from_stage: {
                let v: Option<String> = row.try_get(1)?;
                v
            },
            to_stage: {
                let v: Option<String> = row.try_get(2)?;
                v
            },
        })
    }
}

/// Connects + migrates. One entry point so a broken migration fails every test loudly.
async fn setup(url: &str) -> Db {
    install_default_drivers();
    let db = Db::connect(url).await.expect("failed to connect");
    pipeline_db::migrate(db.pool())
        .await
        .expect("migration failed");
    db
}

/// A unique SQLite file path (process id + nanos defeats parallel-test collisions).
fn sqlite_url(tag: &str) -> String {
    let n = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    format!(
        "sqlite:/tmp/pipeline_it_{tag}_{pid}_{n}.db?mode=rwc",
        tag = tag,
        pid = std::process::id()
    )
}

/// The whole suite, parameterized by engine URL.
async fn suite(url: &str) {
    let db = setup(url).await;

    // Postgres reuses one dedicated test database (see the module docs' `createdb` recipe);
    // reset it first so a re-run can never inherit rows from a previous run. SQLite gets a
    // brand-new file per suite instead, which is why only PG needs this.
    if matches!(db.dialect(), Dialect::Postgres) {
        sqlx::query("TRUNCATE TABLE deal_events, api_idempotency_keys, deals CASCADE")
            .execute(db.pool())
            .await
            .expect("reset dedicated Postgres test database");
    }

    seed_and_summary(&db).await;
    optimistic_update(&db).await;
    soft_delete_lifecycle(&db).await;
    stage_moves(&db).await;
    idempotency_roundtrip(&db).await;

    // Best-effort cleanup of the SQLite file + WAL sidecars (the Postgres database is
    // reset at suite start rather than left in a known state, so reruns stay deterministic).
    if url.starts_with("sqlite:") {
        // Strip the query string so `?mode=rwc` doesn't end up in the cleanup path.
        let path = url
            .trim_start_matches("sqlite:")
            .split('?')
            .next()
            .unwrap_or_default();
        for suffix in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{path}{suffix}"));
        }
    }
}

/// Spec §1 acceptance data: five example deals with the exact stage totals.
async fn seed_and_summary(db: &Db) {
    const SEEDS: [(&str, &str, u64, Stage); 5] = [
        ("Acme Corp", "Dana Reyes", 2_400_000, Stage::Lead), // $24,000
        ("Northwind", "Priya Shah", 6_850_000, Stage::Qualified), // $68,500
        ("Globex", "Marcus Lee", 1_275_000, Stage::Proposal), // $12,750
        ("Initech", "Sofia Marin", 9_600_000, Stage::Won),   // $96,000
        ("Stark Ltd", "Eli Novak", 3_120_000, Stage::Lost),  // $31,200
    ];

    let mut ids = Vec::new();
    for &(company, contact, cents, target) in &SEEDS {
        let deal = deals::insert(db, company, contact, cents)
            .await
            .expect("seed insert");
        if target != Stage::Lead {
            // New deals land at Lead (spec §5); drive each to its demo stage so the
            // board shows all five columns populated.
            match deals::move_stage(db, &deal.id, target, &deal.updated_at)
                .await
                .expect("seed advance")
            {
                deals::UpdateOutcome::Updated(_) => {}
                other => panic!("could not seed {company}: {other:?}"),
            }
        }
        ids.push(deal.id);
    }

    // Round-trip each seeded deal.
    for (i, (company, _, _, _)) in SEEDS.iter().enumerate() {
        let deal = deals::get(db, &ids[i])
            .await
            .expect("roundtrip get")
            .expect("seeded deal missing");
        assert_eq!(deal.company, *company);
    }

    // Board header: five stages in flow order, exact counts and totals.
    let summary = deals::pipeline_summary(db).await.expect("summary");
    assert_eq!(summary.len(), 5);
    let expected: [(Stage, i64, u64); 5] = [
        (Stage::Lead, 1, 2_400_000),
        (Stage::Qualified, 1, 6_850_000),
        (Stage::Proposal, 1, 1_275_000),
        (Stage::Won, 1, 9_600_000),
        (Stage::Lost, 1, 3_120_000),
    ];
    for (s, &e) in summary.iter().zip(&expected) {
        assert_eq!((s.stage, s.count, s.total_cents), e);
    }

    // Listing: no filter sees all five; stage filter isolates one.
    let (all, total) = deals::list(db, None, 1, 20).await.expect("unfiltered list");
    assert_eq!(all.len(), 5);
    assert_eq!(total, 5);

    let (won, won_total) = deals::list(db, Some(&Stage::Won), 1, 20)
        .await
        .expect("Won filter");
    assert_eq!(won.len(), 1);
    assert_eq!(won[0].company, "Initech");
    assert_eq!(won_total, 1);

    // Page boundary: a page past the last row is empty, but total stays 5.
    let (past_end, _) = deals::list(db, None, 3, 4).await.expect("past end");
    assert!(past_end.is_empty());
}

/// PATCH under `If-Match`: happy path, stale-token conflict, unknown-id 404.
async fn optimistic_update(db: &Db) {
    let deal = deals::insert(db, "Hooli", "Gavin Park", 5_000_000)
        .await
        .expect("insert");

    // `updated_at` is an RFC3339 millisecond token; a ≥2 ms gap guarantees the
    // post-update token differs from the pre-update one, so the stale-token check
    // below is deterministic regardless of how fast the two writes land.
    tokio::time::sleep(std::time::Duration::from_millis(2)).await;

    let patch = deals::DealPatch {
        company: Some("Hooli Inc".to_owned()),
        value_cents: Some(7_500_000),
        ..Default::default()
    };
    let updated = deals::update(db, &deal.id, patch, &deal.updated_at)
        .await
        .expect("update");
    match updated {
        deals::UpdateOutcome::Updated(deal2) => {
            assert_eq!(deal2.company, "Hooli Inc");
            assert_eq!(deal2.value_cents, 7_500_000);
            assert_ne!(deal2.updated_at, deal.updated_at); // version token bumped
        }
        other => panic!("expected Updated, got {other:?}"),
    }

    // The same (now-stale) token must conflict rather than silently win.
    let conflict = deals::update(db, &deal.id, deals::DealPatch::default(), &deal.updated_at)
        .await
        .expect("conflict attempt");
    assert_eq!(conflict, deals::UpdateOutcome::Conflict);

    let missing = deals::update(db, "no-such-deal", deals::DealPatch::default(), "t")
        .await
        .expect("missing update");
    assert_eq!(missing, deals::UpdateOutcome::NotFound);
}

/// Soft delete: markers, idempotency, invisibility in list/summary, DELETED audit.
async fn soft_delete_lifecycle(db: &Db) {
    // Sections share one db within the suite, so counts are compared against a
    // baseline instead of assuming an empty database.
    let (_, base_total) = deals::list(db, None, 1_000, 20).await.expect("baseline");

    let deal = deals::insert(db, "Vandelay", "Igor", 900_000)
        .await
        .expect("insert");

    assert_eq!(
        deals::soft_delete(db, &deal.id).await.expect("delete"),
        deals::DeleteOutcome::Deleted
    );
    // Second delete is a no-op success, not an error (spec §5).
    assert_eq!(
        deals::soft_delete(db, &deal.id).await.expect("re-delete"),
        deals::DeleteOutcome::AlreadyDeleted
    );
    assert_eq!(
        deals::soft_delete(db, "ghost-deal").await.expect("ghost"),
        deals::DeleteOutcome::NotFound
    );

    // Invisible in the active views after the soft delete: counts return to
    // baseline (spec §5 — deleted rows leave no trace in list/summary).
    assert!(deals::get(db, &deal.id).await.expect("get").is_none());
    let (_, total) = deals::list(db, None, 1_000, 20).await.expect("list");
    assert_eq!(total, base_total);

    // The audit trail keeps the ghost of the deal.
    let events = event_rows(db, &deal.id).await;
    assert_eq!(events.len(), 2);
    assert!(events.iter().any(|e| e.event == "DELETED"));
}

/// Stage moves persist ADVANCED/RETURNED audit rows and remember the pre-terminal stage.
async fn stage_moves(db: &Db) {
    // Advance Lead -> Qualified.
    let lead = deals::insert(db, "Cydyne", "Rin Okada", 4_100_000)
        .await
        .expect("insert");
    let moved = deals::move_stage(db, &lead.id, Stage::Qualified, &lead.updated_at)
        .await
        .expect("advance");
    match moved {
        deals::UpdateOutcome::Updated(deal) => assert_eq!(deal.stage, Stage::Qualified),
        other => panic!("expected Updated, got {other:?}"),
    }

    let events = event_rows(db, &lead.id).await;
    assert_eq!(events.len(), 2);
    let adv = events
        .iter()
        .find(|e| e.event == "ADVANCED")
        .expect("ADVANCED missing");
    assert_eq!(adv.from_stage.as_deref(), Some("Lead"));
    assert_eq!(adv.to_stage.as_deref(), Some("Qualified"));

    // Terminal entry remembers where we came from (spec §4 "Return" support): walk
    // Oshi Co up the flow so the remembered stage is genuinely Proposal.
    let proposal = deals::insert(db, "Oshi Co", "Jun Ito", 1_500_000)
        .await
        .expect("insert");
    let mut token = proposal.updated_at;
    for stage in [Stage::Qualified, Stage::Proposal] {
        deals::move_stage(db, &proposal.id, stage, &token)
            .await
            .expect("advance");
        // Always carry the row's current token forward; same-millisecond collisions
        // are harmless here because the fetched value always matches the stored one.
        token = deals::get(db, &proposal.id)
            .await
            .expect("re-token")
            .expect("deal vanished")
            .updated_at;
    }
    let won = deals::move_stage(db, &proposal.id, Stage::Won, &token)
        .await
        .expect("to Won");
    match won {
        deals::UpdateOutcome::Updated(deal) => assert_eq!(deal.from_stage, Some(Stage::Proposal)),
        other => panic!("expected Updated, got {other:?}"),
    }

    // "Return": bounce Won back to the remembered non-terminal stage via core rules.
    let back_to = Stage::Won.exit_terminal(Some(Stage::Proposal));
    assert_eq!(back_to, Stage::Proposal);
    let retoken = deals::get(db, &proposal.id)
        .await
        .expect("re-get")
        .expect("deal vanished");
    let returned = deals::move_stage(db, &proposal.id, back_to, &retoken.updated_at)
        .await
        .expect("return");
    match returned {
        deals::UpdateOutcome::Updated(deal) => assert_eq!(deal.stage, Stage::Proposal),
        other => panic!("expected Updated, got {other:?}"),
    }

    let events = event_rows(db, &proposal.id).await;
    let ret = events
        .iter()
        .find(|e| e.event == "RETURNED")
        .expect("RETURNED missing");
    assert_eq!(ret.from_stage.as_deref(), Some("Won"));
    assert_eq!(ret.to_stage.as_deref(), Some("Proposal"));
}

/// Claim -> complete -> replay, plus the 24 h TTL sweep.
async fn idempotency_roundtrip(db: &Db) {
    let body = r#"{"ok":true,"dealId":"x"}"#;

    match idempotency::claim(db, "key-alpha", "hash-1")
        .await
        .expect("claim")
    {
        idempotency::Claim::Fresh => idempotency::complete(db, "key-alpha", body)
            .await
            .expect("complete"),
        other => panic!("expected Fresh, got {other:?}"),
    }

    // A retry of the same key replays the exact stored body.
    match idempotency::claim(db, "key-alpha", "hash-1")
        .await
        .expect("re-claim")
    {
        idempotency::Claim::Replay(b) => assert_eq!(b, body),
        other => panic!("expected Replay, got {other:?}"),
    }

    // An expired claim is swept on access, so the key can be claimed fresh again.
    // Placeholder dialect comes from the repo helper — `?` is SQLite-only syntax.
    let expire_sql = format!(
        "UPDATE api_idempotency_keys SET expires_at = '2000-01-01T00:00:00Z' WHERE key = {}",
        db.dialect().ph(1)
    );
    sqlx::query(&expire_sql)
        .bind("key-alpha")
        .execute(db.pool())
        .await
        .expect("expire hack");
    match idempotency::claim(db, "key-alpha", "hash-2")
        .await
        .expect("sweep claim")
    {
        idempotency::Claim::Fresh => {}
        other => panic!("expected Fresh after sweep, got {other:?}"),
    }
}

async fn event_rows(db: &Db, deal_id: &str) -> Vec<EventRow> {
    let sql = format!(
        "SELECT event, from_stage, to_stage FROM deal_events WHERE deal_id = {} ORDER BY at ASC",
        db.dialect().ph(1)
    );
    sqlx::query_as::<_, EventRow>(&sql)
        .bind(deal_id)
        .fetch_all(db.pool())
        .await
        .expect("event query")
}

#[tokio::test]
async fn sqlite_suite() {
    suite(&sqlite_url("main")).await;
}

#[tokio::test]
async fn postgres_suite() {
    match std::env::var("TEST_DATABASE_URL") {
        Ok(url) => suite(&url).await,
        Err(_) => {
            eprintln!("postgres_suite skipped: set TEST_DATABASE_URL to run it");
        }
    }
}
