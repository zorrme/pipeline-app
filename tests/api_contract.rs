//! Contract suite (§8.3, Phase 4): every endpoint and status code in the spec §5 table,
//! served by the same [`pipeline_api::app`] router that `dev-server` and the Vercel
//! functions mount — so what these tests pin is exactly what ships.
//!
//! Each test boots its own SQLite file through [`pipeline_api::boot`] (explicit URL, no
//! process environment), so `cargo test` runs them in parallel with zero shared state.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};

use axum_test::TestServer;
use http::StatusCode;
use pipeline_api::{AppState, boot};
use serde_json::{Value, json};

/// Unique temp DB path per test (name + sequence + pid) so parallel tests never share a file.
fn db_url_for(name: &str) -> String {
    static SEQ: AtomicU32 = AtomicU32::new(0);
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    let path: PathBuf = std::env::temp_dir().join(format!(
        "pipeline-api-{name}-{seq}-{}.db",
        std::process::id()
    ));
    format!("sqlite:{}", path.display())
}

/// Boots a state and mounts the production router, ready to poke over real HTTP.
async fn setup(name: &str, api_key: Option<&str>) -> (AppState, TestServer) {
    let url = db_url_for(name);
    let state = boot(&url, api_key).await.expect("boot failed");
    let router = pipeline_api::app(state.clone());
    (state, TestServer::new(router))
}

/// Creates a deal and returns the full 201 body as JSON.
async fn new_deal(server: &TestServer, company: &str, contact: &str, value_cents: u64) -> Value {
    let body = json!({ "company": company, "contact": contact, "valueCents": value_cents });
    server
        .post("/api/v1/deals")
        .json(&body)
        .await
        .assert_status(StatusCode::CREATED)
        .json()
}

/// Asserts <status> plus an error envelope carrying `code`; returns the `error` object.
fn expect_error(res: &axum_test::TestResponse, code: &str, status: StatusCode) -> Value {
    res.assert_status(status);
    let envelope = res.json::<Value>();
    assert_eq!(
        envelope["error"]["code"].as_str(),
        Some(code),
        "unexpected error code; body was {envelope}"
    );
    envelope["error"].clone()
}

/// Pulls `(field, reason)` pairs out of a validation 422's `details` array.
fn field_details(err: &Value) -> Vec<(String, String)> {
    err["details"]
        .as_array()
        .expect("validation errors must carry details")
        .iter()
        .map(|d| {
            (
                d["field"].as_str().unwrap().to_owned(),
                d["reason"].as_str().unwrap().to_owned(),
            )
        })
        .collect()
}

// ==================== Health, creation shape, validation ====================

#[tokio::test]
async fn healthz_and_create_shape() {
    let (_state, server) = setup("health-create", None).await;

    // healthz must answer before anything else — it proves liveness pre-auth.
    let health = server
        .get("/api/v1/healthz")
        .await
        .assert_status_ok()
        .json::<Value>();
    assert_eq!(health["status"], json!("ok"));

    let created = new_deal(&server, "Acme Corp", "Sam Lee", 500_000).await;

    // Money crosses the wire as cents; edge naming is camelCase (§5).
    assert_eq!(created["company"], json!("Acme Corp"));
    assert_eq!(created["valueCents"], json!(500_000));
    assert!(
        created.get("value_cents").is_none(),
        "snake_case leaked past the edge"
    );
    assert_eq!(created["stage"], json!("Lead"));
    assert!(!created["createdAt"].as_str().unwrap().is_empty());
    assert!(!created["updatedAt"].as_str().unwrap().is_empty());

    // Missing fields: structured 422 with a `body` detail — never axum's plain-text rejection.
    let err = expect_error(
        &server.post("/api/v1/deals").json(&json!({})).await,
        "VALIDATION_ERROR",
        StatusCode::UNPROCESSABLE_ENTITY,
    );
    assert_eq!(field_details(&err)[0].0, "body");

    // Blank company fails the same rule the DB CHECK constraint enforces (§7).
    let err = expect_error(
        &server
            .post("/api/v1/deals")
            .json(&json!({ "company": "   ", "contact": "X", "valueCents": 10 }))
            .await,
        "VALIDATION_ERROR",
        StatusCode::UNPROCESSABLE_ENTITY,
    );
    let details = field_details(&err);
    assert_eq!(details[0].0, "company");
    assert!(details[0].1.contains("non-blank"));

    // All field problems are reported together in one 422 (spec: details array).
    let err = expect_error(
        &server
            .post("/api/v1/deals")
            .json(&json!({ "company": "", "contact": "", "valueCents": 1_000_000_000_001u64 }))
            .await,
        "VALIDATION_ERROR",
        StatusCode::UNPROCESSABLE_ENTITY,
    );
    let details = field_details(&err);
    assert_eq!(
        details.len(),
        3,
        "company + contact + valueCents should all be flagged"
    );
    let fields: Vec<&str> = details.iter().map(|(f, _)| f.as_str()).collect();
    assert!(
        fields.contains(&"company")
            && fields.contains(&"contact")
            && fields.contains(&"valueCents")
    );
}

// ==================== List pagination + stage filter ====================

#[tokio::test]
async fn pagination_and_stage_filter() {
    let (_state, server) = setup("pagination", None).await;
    for i in 0..6 {
        new_deal(&server, &format!("Co{i}"), "rep", 10_000).await;
    }

    let all = server
        .get("/api/v1/deals")
        .await
        .assert_status_ok()
        .json::<Value>();
    assert_eq!(all["pagination"]["total"], json!(6));
    assert_eq!(all["data"].as_array().unwrap().len(), 6);
    let ids: Vec<String> = all["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["id"].as_str().unwrap().to_owned())
        .collect();

    // Two moves give the stage filter real members to find.
    server
        .post(&format!("/api/v1/deals/{}/advance", ids[0]))
        .await
        .assert_status_ok();
    server
        .post(&format!("/api/v1/deals/{}/advance", ids[1]))
        .await
        .assert_status_ok();

    let qualified = server
        .get("/api/v1/deals?stage=Qualified")
        .await
        .assert_status_ok()
        .json::<Value>();
    assert_eq!(qualified["pagination"]["total"], json!(2));
    let rows = qualified["data"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    assert!(
        rows.iter().all(|d| d["stage"] == "Qualified"),
        "filter must not leak other stages"
    );

    // Page through with an explicit size: 6 deals at pageSize 2 is three full pages.
    let p1 = server
        .get("/api/v1/deals?pageSize=2&page=1")
        .await
        .assert_status_ok()
        .json::<Value>();
    assert_eq!(p1["pagination"]["pageCount"], json!(3));
    assert_eq!(p1["data"].as_array().unwrap().len(), 2);
    let p3 = server
        .get("/api/v1/deals?pageSize=2&page=3")
        .await
        .assert_status_ok()
        .json::<Value>();
    assert_eq!(
        p3["data"].as_array().unwrap().len(),
        2,
        "6 deals at size 2 → pages are 2/2/2"
    );

    // Oversized pageSize clamps to PAGE_SIZE_MAX instead of failing or blowing up memory.
    let big = server
        .get("/api/v1/deals?pageSize=5000")
        .await
        .assert_status_ok()
        .json::<Value>();
    assert_eq!(big["pagination"]["pageSize"], json!(100));

    // Bad input is a structured 400 — never a panic, never axum's default plain text.
    let err = expect_error(
        &server.get("/api/v1/deals?page=abc").await,
        "BAD_REQUEST",
        StatusCode::BAD_REQUEST,
    );
    assert!(err["message"].as_str().unwrap().contains("page"));
    let err = expect_error(
        &server.get("/api/v1/deals?stage=Gold").await,
        "BAD_REQUEST",
        StatusCode::BAD_REQUEST,
    );
    assert!(
        err["message"].as_str().unwrap().contains("Gold"),
        "400 should name the bad value"
    );

    // Filtering on a stage nobody has moved to is an empty page, not an error.
    let empty = server
        .get("/api/v1/deals?stage=Won")
        .await
        .assert_status_ok()
        .json::<Value>();
    assert_eq!(empty["data"].as_array().unwrap().len(), 0);
}

// ==================== PATCH optimistic locking ====================

#[tokio::test]
async fn patch_requires_matching_version() {
    let (_state, server) = setup("patch", None).await;
    let deal = new_deal(&server, "Beta Inc", "Ana Park", 250_000).await;
    let id = deal["id"].as_str().unwrap();
    let url = format!("/api/v1/deals/{id}");
    let token = deal["updatedAt"].as_str().unwrap().to_owned();

    // If-Match is the optimistic-lock contract (§5): without it a patch is meaningless.
    let err = expect_error(
        &server
            .patch(&url)
            .json(&json!({ "company": "Beta v2" }))
            .await,
        "BAD_REQUEST",
        StatusCode::BAD_REQUEST,
    );
    assert!(err["message"].as_str().unwrap().contains("If-Match"));

    // A valid patch moves `updated_at` — which is the next read's version token.
    let updated = server
        .patch(&url)
        .add_header("if-match", &token)
        .json(&json!({ "company": "Beta v2" }))
        .await
        .assert_status_ok()
        .json::<Value>();
    assert_eq!(updated["company"], json!("Beta v2"));
    assert_ne!(
        updated["updatedAt"].as_str(),
        Some(token.as_str()),
        "patch must bump the version"
    );

    // Wait 2 ms so the fresh `updated_at` is guaranteed different down to the millisecond
    // (the token is an RFC3339-UTC string; a same-ms collision would make this flaky).
    tokio::time::sleep(std::time::Duration::from_millis(2)).await;

    // Replaying a stale token is rejected — the client must refetch and retry (§5).
    expect_error(
        &server
            .patch(&url)
            .add_header("if-match", &token)
            .json(&json!({ "contact": "Ana P." }))
            .await,
        "VERSION_CONFLICT",
        StatusCode::CONFLICT,
    );

    // Unknown deal with a well-formed token is 404 (soft-deleted rows are invisible too;
    // that case is covered in `delete_is_idempotent_and_hides_deals`).
    expect_error(
        &server
            .patch("/api/v1/deals/ghost-9000")
            .add_header("if-match", "whatever")
            .json(&json!({"company":"Ghost"}))
            .await,
        "NOT_FOUND",
        StatusCode::NOT_FOUND,
    );

    // An empty patch object is a bad request, not a silent no-op.
    expect_error(
        &server
            .patch(&url)
            .add_header("if-match", updated["updatedAt"].as_str().unwrap())
            .json(&json!({}))
            .await,
        "BAD_REQUEST",
        StatusCode::BAD_REQUEST,
    );
}

// ==================== Soft delete ====================

#[tokio::test]
async fn delete_is_idempotent_and_hides_deals() {
    let (_state, server) = setup("delete", None).await;
    let deal = new_deal(&server, "Gamma LLC", "Rae Fox", 77_700).await;
    let id = deal["id"].as_str().unwrap();

    // Delete is success-idempotent (§5): repeating it is still 204, not a 404.
    server
        .delete(&format!("/api/v1/deals/{id}"))
        .await
        .assert_status_no_content();
    server
        .delete(&format!("/api/v1/deals/{id}"))
        .await
        .assert_status_no_content();

    // Soft-deleted rows never reappear on any list surface.
    let all = server
        .get("/api/v1/deals")
        .await
        .assert_status_ok()
        .json::<Value>();
    assert_eq!(all["pagination"]["total"], json!(0));

    // And they stop accepting writes: patch and advance both report NOT_FOUND.
    expect_error(
        &server
            .patch(&format!("/api/v1/deals/{id}"))
            .add_header("if-match", deal["updatedAt"].as_str().unwrap())
            .json(&json!({"company":"x"}))
            .await,
        "NOT_FOUND",
        StatusCode::NOT_FOUND,
    );
    expect_error(
        &server.post(&format!("/api/v1/deals/{id}/advance")).await,
        "NOT_FOUND",
        StatusCode::NOT_FOUND,
    );

    // Unknown ids 404 the same way.
    expect_error(
        &server.delete("/api/v1/deals/nope-nope").await,
        "NOT_FOUND",
        StatusCode::NOT_FOUND,
    );
}

// ==================== Stage machine + pipeline rollup ====================

#[tokio::test]
async fn stage_flow_and_pipeline_rollup() {
    let (_state, server) = setup("flow", None).await;
    let deal = new_deal(&server, "Delta Co", "Jo Kim", 123_400).await; // $1,234.00
    let id = deal["id"].as_str().unwrap();
    let advance_url = format!("/api/v1/deals/{id}/advance");

    // Lead → Qualified (the response body is the first advance's output).
    let qualified = server
        .post(&advance_url)
        .await
        .assert_status_ok()
        .json::<Value>();
    assert_eq!(qualified["stage"], json!("Qualified"));
    let proposal = server
        .post(&advance_url)
        .await
        .assert_status_ok()
        .json::<Value>();
    assert_eq!(proposal["stage"], json!("Proposal"));

    // Terminal entry remembers the origin so Return can bounce back (§4).
    let won = server
        .post(&advance_url)
        .await
        .assert_status_ok()
        .json::<Value>();
    assert_eq!(won["stage"], json!("Won"));
    assert_eq!(won["fromStage"], json!("Proposal"));

    // Board rollup: all five stages present, zero-filled in ALL order (§5 summary).
    let board = server
        .get("/api/v1/pipeline")
        .await
        .assert_status_ok()
        .json::<Value>();
    let summary = board["summary"].as_array().unwrap();
    assert_eq!(summary.len(), 5);
    let stages: Vec<&str> = summary
        .iter()
        .map(|s| s["stage"].as_str().unwrap())
        .collect();
    assert_eq!(stages, vec!["Lead", "Qualified", "Proposal", "Won", "Lost"]);
    let won_row = summary.iter().find(|s| s["stage"] == "Won").unwrap();
    assert_eq!(won_row["count"], json!(1));
    assert_eq!(
        won_row["totalCents"],
        json!(123_400),
        "rollup must sum cents, not display dollars"
    );
    assert_eq!(board["data"].as_array().unwrap().len(), 1);

    // Terminal stages have no forward path (§5 state machine).
    expect_error(
        &server.post(&advance_url).await,
        "NOT_ADVANCEABLE",
        StatusCode::UNPROCESSABLE_ENTITY,
    );

    // Return exits a terminal stage to the remembered origin.
    let back = server
        .post(&format!("/api/v1/deals/{id}/return"))
        .await
        .assert_status_ok()
        .json::<Value>();
    assert_eq!(back["stage"], json!("Proposal"));
    let board2 = server
        .get("/api/v1/pipeline")
        .await
        .assert_status_ok()
        .json::<Value>();
    let summary2 = board2["summary"].as_array().unwrap();
    assert_eq!(
        summary2.iter().find(|s| s["stage"] == "Won").unwrap()["count"],
        json!(0)
    );
    let proposal_row = summary2.iter().find(|s| s["stage"] == "Proposal").unwrap();
    assert_eq!(proposal_row["count"], json!(1));
    assert_eq!(proposal_row["totalCents"], json!(123_400));

    // Returning a Lead has no earlier stage (§5 NO_RETURN_PATH).
    let fresh = new_deal(&server, "Echo Ltd", "Mo Ruiz", 7).await;
    let fresh_id = fresh["id"].as_str().unwrap();
    expect_error(
        &server
            .post(&format!("/api/v1/deals/{fresh_id}/return"))
            .await,
        "NO_RETURN_PATH",
        StatusCode::UNPROCESSABLE_ENTITY,
    );
}

// ==================== Idempotency-key replays ====================

#[tokio::test]
async fn idempotent_create_replays_verbatim() {
    let (_state, server) = setup("replay", None).await;
    let body = json!({ "company": "Foxtrot GmbH", "contact": "Kai Brandt", "valueCents": 9_900 });

    // `into_bytes` consumes the response, so each capture binds it first.
    let res = server
        .post("/api/v1/deals")
        .add_header("idempotency-key", "key-alpha-1")
        .json(&body)
        .await;
    res.assert_status(StatusCode::CREATED);
    let first = res.into_bytes();

    // A retry with the same key and body replays the stored response verbatim.
    let res = server
        .post("/api/v1/deals")
        .add_header("idempotency-key", "key-alpha-1")
        .json(&body)
        .await;
    res.assert_status(StatusCode::CREATED);
    let second = res.into_bytes();

    // A retry must replay the original response byte-for-byte (same id, same timestamps).
    assert_eq!(
        first, second,
        "replay response must be identical to the original"
    );

    // The retried call didn't create a second deal.
    let all = server
        .get("/api/v1/deals")
        .await
        .assert_status_ok()
        .json::<Value>();
    assert_eq!(all["pagination"]["total"], json!(1));

    // Same key + different payload still replays the original (§5): the key is the unit.
    let res = server
        .post("/api/v1/deals")
        .add_header("idempotency-key", "key-alpha-1")
        .json(&json!({ "company": "Other Co", "contact": "X", "valueCents": 1 }))
        .await;
    res.assert_status(StatusCode::CREATED);
    let third = res.into_bytes();
    assert_eq!(first, third);

    // Keys are independent: a fresh key creates normally.
    server
        .post("/api/v1/deals")
        .add_header("idempotency-key", "key-beta-2")
        .json(&body)
        .await
        .assert_status(StatusCode::CREATED);
    let all = server
        .get("/api/v1/deals")
        .await
        .assert_status_ok()
        .json::<Value>();
    assert_eq!(all["pagination"]["total"], json!(2));
}

// ==================== Locked mode (§7 API-key gate) ====================

#[tokio::test]
async fn locked_mode_gates_writes_only() {
    let (_state, server) = setup("locked", Some("s3cr3t-key")).await;
    let body = json!({ "company": "Golf SA", "contact": "Omar V.", "valueCents": 42_000 });

    // Writes are gated (§7): missing key and wrong key both get a structured 401.
    expect_error(
        &server.post("/api/v1/deals").json(&body).await,
        "UNAUTHORIZED",
        StatusCode::UNAUTHORIZED,
    );
    expect_error(
        &server
            .post("/api/v1/deals")
            .add_header("x-pipeline-key", "wrong-key")
            .json(&body)
            .await,
        "UNAUTHORIZED",
        StatusCode::UNAUTHORIZED,
    );

    // The right key works — and reads stay open regardless (§7: reads are never gated).
    server
        .post("/api/v1/deals")
        .add_header("x-pipeline-key", "s3cr3t-key")
        .json(&body)
        .await
        .assert_status(StatusCode::CREATED);
    server.get("/api/v1/healthz").await.assert_status_ok();
    server
        .get("/api/v1/deals?pageSize=2")
        .await
        .assert_status_ok();
    server.get("/api/v1/pipeline").await.assert_status_ok();

    // Deletes are writes too.
    let all = server
        .get("/api/v1/deals?stage=Lead")
        .await
        .assert_status_ok()
        .json::<Value>();
    let id = all["data"][0]["id"].as_str().unwrap();
    expect_error(
        &server.delete(&format!("/api/v1/deals/{id}")).await,
        "UNAUTHORIZED",
        StatusCode::UNAUTHORIZED,
    );
}

// ==================== Write rate limit (§7) ====================

#[tokio::test]
async fn writes_are_rate_limited_reads_are_not() {
    for _attempt in 0..3 {
        let (_state, server) = setup("rate-limit", None).await;
        let body = json!({ "company": "Hotel Ltd", "contact": "Ivy L.", "valueCents": 1 });

        // Burst past WRITE_RATE_LIMIT_PER_MINUTE (60) writes from one client inside a
        // single minute window: at least one write must come back 429 RATE_LIMITED.
        let mut limited = None;
        for _ in 0..130 {
            let res = server.post("/api/v1/deals").json(&body).await;
            if res.status_code() == StatusCode::TOO_MANY_REQUESTS {
                limited = Some(res);
                break;
            }
        }

        // Reads are never limited (§7) — even here they keep answering 200.
        for _ in 0..20 {
            server.get("/api/v1/deals").await.assert_status_ok();
        }
        server.get("/api/v1/healthz").await.assert_status_ok();

        if let Some(res) = limited {
            let err = res.json::<Value>();
            assert_eq!(
                err["error"]["code"],
                json!("RATE_LIMITED"),
                "429 must carry the documented code"
            );
            return;
        }
    }
    panic!("130-write burst never tripped the limiter across 3 fresh minute windows");
}
