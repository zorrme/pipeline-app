//! `src/lib.rs` — the API layer (spec §5 contract, Phase 4).
//!
//! One router shared by the local dev server, the Vercel functions and the contract
//! tests (§8.3), so behaviour can never drift between deployment shapes.
//!
//! JSON at the HTTP edge is camelCase (matching `totalCents` / `pageSize` in §5);
//! snake_case survives only as DB column names inside SQL. Money crosses the wire as
//! integer cents (`valueCents`) and is formatted client-side.
//!
//! Error contract (§5): every non-2xx body is
//! `{ "error": { "code", "message", "details?" } }`, statuses mapped exactly per the
//! spec table; `500` never leaks internals.

use std::collections::HashMap;
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{SystemTime, UNIX_EPOCH};

use axum::body::Body;
use axum::extract::{Query, State};
use axum::http::{HeaderMap, Method, Request, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, patch, post};
use axum::{Json, Router};
use http::HeaderValue;
use http::header::CONTENT_TYPE;
use pipeline_core::ALL;
use pipeline_core::validation::{COMPANY_MAX_LEN, CONTACT_MAX_LEN, PAGE_SIZE_MAX};
use pipeline_core::{Stage, VALUE_CENTS_MAX};
use pipeline_db::{Db, deals, idempotency};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// Fixed-window write rate limit per client (§7). Reads are never limited.
pub const WRITE_RATE_LIMIT_PER_MINUTE: u32 = 60;
const IDEMPOTENCY_HEADER: &str = "idempotency-key";
const IF_MATCH_HEADER: &str = "if-match";
const API_KEY_HEADER: &str = "x-pipeline-key";

// ==================== Error envelope (§5) ====================

#[derive(Debug, Serialize)]
pub struct ErrorEnvelope {
    pub error: ErrorBody,
}

#[derive(Debug, Serialize)]
pub struct ErrorBody {
    code: String,
    message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    details: Option<Vec<FieldDetail>>,
}

#[derive(Debug, Clone, Serialize)]
pub struct FieldDetail {
    pub field: String,
    pub reason: String,
}

/// One error shape for every non-2xx response; status + machine-readable code are
/// fixed per variant (spec §5 status mapping).
#[derive(Debug, Clone)]
pub enum ApiError {
    BadRequest(String),
    Unauthorized(String),
    NotFound {
        id: String,
    },
    /// PATCH/move stale `If-Match` token — client must refetch and retry (§5).
    VersionConflict,
    /// Stage-machine rule fired (NOT_ADVANCEABLE / NO_RETURN_PATH); code string
    /// comes straight from [`pipeline_core::CoreError::code`].
    Domain {
        code: String,
        message: String,
    },
    Validation(Vec<FieldDetail>),
    RateLimited,
    /// Never carries an internal detail; see §5 "500 never leaks internals".
    Internal,
}

impl ApiError {
    fn status(&self) -> StatusCode {
        match self {
            ApiError::BadRequest(_) => StatusCode::BAD_REQUEST,
            ApiError::Unauthorized(_) => StatusCode::UNAUTHORIZED,
            ApiError::NotFound { .. } => StatusCode::NOT_FOUND,
            ApiError::VersionConflict => StatusCode::CONFLICT,
            ApiError::Domain { .. } | ApiError::Validation(_) => StatusCode::UNPROCESSABLE_ENTITY,
            ApiError::RateLimited => StatusCode::TOO_MANY_REQUESTS,
            ApiError::Internal => StatusCode::INTERNAL_SERVER_ERROR,
        }
    }

    fn code(&self) -> String {
        match self {
            ApiError::BadRequest(_) => "BAD_REQUEST".to_owned(),
            ApiError::Unauthorized(_) => "UNAUTHORIZED".to_owned(),
            ApiError::NotFound { .. } => "NOT_FOUND".to_owned(),
            ApiError::VersionConflict => "VERSION_CONFLICT".to_owned(),
            ApiError::Domain { code, .. } => code.clone(),
            ApiError::Validation(_) => "VALIDATION_ERROR".to_owned(),
            ApiError::RateLimited => "RATE_LIMITED".to_owned(),
            ApiError::Internal => "INTERNAL_ERROR".to_owned(),
        }
    }

    fn message(&self) -> String {
        match self {
            ApiError::BadRequest(m) | ApiError::Unauthorized(m) => m.clone(),
            ApiError::NotFound { id } => {
                format!("no live deal with id `{id}` (soft-deleted deals are not found too)")
            }
            ApiError::VersionConflict => {
                "deal changed since your read; refetch and retry with the fresh updated_at".into()
            }
            ApiError::Domain { message, .. } => message.clone(),
            ApiError::Validation(_) => "invalid request payload".to_owned(),
            ApiError::RateLimited => "too many write requests per minute for this client".into(),
            ApiError::Internal => "internal error".to_owned(),
        }
    }

    fn details(&self) -> Option<Vec<FieldDetail>> {
        match self {
            ApiError::Validation(d) if !d.is_empty() => Some(d.clone()),
            _ => None,
        }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let body = Json(ErrorEnvelope {
            error: ErrorBody {
                code: self.code(),
                message: self.message(),
                details: self.details(),
            },
        });
        (self.status(), body).into_response()
    }
}

// ==================== DTOs (camelCase at the edge) ====================

#[derive(Debug, Clone, Serialize)]
pub struct DealOut {
    pub id: String,
    pub company: String,
    pub contact: String,
    #[serde(rename = "valueCents")]
    pub value_cents: u64,
    pub stage: String,
    #[serde(rename = "fromStage", skip_serializing_if = "Option::is_none")]
    pub from_stage: Option<String>,
    #[serde(rename = "createdAt")]
    pub created_at: String,
    #[serde(rename = "updatedAt")]
    pub updated_at: String,
}

impl From<&pipeline_db::models::Deal> for DealOut {
    fn from(d: &pipeline_db::models::Deal) -> Self {
        Self {
            id: d.id.clone(),
            company: d.company.clone(),
            contact: d.contact.clone(),
            value_cents: d.value_cents,
            stage: d.stage.display().to_string(),
            from_stage: d.from_stage.map(|s| s.display().to_string()),
            created_at: d.created_at.clone(),
            updated_at: d.updated_at.clone(),
        }
    }
}

#[derive(Debug, Deserialize)]
pub struct DealIn {
    pub company: String,
    pub contact: String,
    #[serde(rename = "valueCents")]
    pub value_cents: u64,
}

/// Partial update body (all fields optional); validated field-by-field at the edge.
#[derive(Debug, Default, Deserialize)]
pub struct DealPatchIn {
    pub company: Option<String>,
    pub contact: Option<String>,
    #[serde(rename = "valueCents")]
    pub value_cents: Option<u64>,
}

impl DealPatchIn {
    fn is_empty(&self) -> bool {
        self.company.is_none() && self.contact.is_none() && self.value_cents.is_none()
    }

    /// Collects *all* field problems in one 422 (spec: details array).
    fn validate(&self) -> Vec<FieldDetail> {
        let mut out = Vec::new();
        if let Some(v) = &self.company {
            out.extend(check_text("company", v, COMPANY_MAX_LEN));
        }
        if let Some(v) = &self.contact {
            out.extend(check_text("contact", v, CONTACT_MAX_LEN));
        }
        if let Some(v) = self.value_cents {
            out.extend(check_value("valueCents", v));
        }
        out
    }
}

fn check_text(field: &str, value: &str, max_len: usize) -> Option<FieldDetail> {
    if value.trim().is_empty() {
        return Some(FieldDetail {
            field: field.to_owned(),
            reason: "required (non-blank)".to_owned(),
        });
    }
    if value.chars().count() > max_len {
        return Some(FieldDetail {
            field: field.to_owned(),
            reason: format!("must be at most {max_len} characters"),
        });
    }
    None
}

fn check_value(field: &str, cents: u64) -> Option<FieldDetail> {
    if cents > VALUE_CENTS_MAX {
        return Some(FieldDetail {
            field: field.to_owned(),
            reason: format!("must be <= {VALUE_CENTS_MAX} cents"),
        });
    }
    None
}

#[derive(Debug, Clone, Serialize)]
pub struct Pagination {
    pub page: u32,
    #[serde(rename = "pageSize")]
    pub page_size: u32,
    pub total: u64,
    #[serde(rename = "pageCount")]
    pub page_count: u32,
}

#[derive(Debug, Serialize)]
pub struct ListResponse {
    pub data: Vec<DealOut>,
    pub pagination: Pagination,
}

/// Board payload (§5): every live deal plus per-stage count + totalCents.
#[derive(Debug, Serialize)]
pub struct PipelineResponse {
    pub data: Vec<DealOut>,
    pub summary: Vec<StageSummaryOut>,
}

#[derive(Debug, Serialize)]
pub struct StageSummaryOut {
    pub stage: String,
    pub count: u64,
    #[serde(rename = "totalCents")]
    pub total_cents: u64,
}

// ==================== Custom extractors ====================

/// JSON body with spec-shaped parse failures (422 with a `body` detail) instead of
/// axum's default rejection text.
pub struct JsonBody<T>(pub T, pub Vec<u8>);

impl<T: serde::de::DeserializeOwned, S: Send + Sync> axum::extract::FromRequest<S> for JsonBody<T> {
    type Rejection = ApiError;

    async fn from_request(
        req: axum::http::Request<axum::body::Body>,
        _state: &S,
    ) -> Result<Self, Self::Rejection> {
        let bytes = axum::body::Bytes::from_request(req, _state)
            .await
            .map_err(|_| ApiError::Internal)?;
        match serde_json::from_slice(&bytes) {
            Ok(value) => Ok(Self(value, bytes.to_vec())),
            Err(e) => Err(ApiError::Validation(vec![FieldDetail {
                field: "body".to_owned(),
                reason: format!("malformed JSON: {e}"),
            }])),
        }
    }
}

/// Parsed `?stage=&page=&pageSize=` for `/api/v1/deals` (§5), produced by
/// [`parse_list_query`] from the raw query.
#[derive(Debug)]
pub struct ListQuery {
    pub stage: Option<Stage>,
    pub page: u32,
    pub page_size: u32,
}

const DEFAULT_PAGE_SIZE: u32 = 25;

/// Raw query values (§5): `serde_urlencoded` decodes `%XX` escapes for us, and all
/// validation lives in [`parse_list_query`] so every bad input becomes a structured
/// error rather than axum's plain-text 400.
#[derive(Debug, Default, Deserialize)]
struct RawListQuery {
    stage: Option<String>,
    page: Option<String>,
    #[serde(rename = "pageSize")]
    page_size: Option<String>,
}

fn parse_list_query(raw: &RawListQuery) -> Result<ListQuery, ApiError> {
    let stage = match raw.stage.as_deref() {
        None => None,
        Some(value) => {
            let stage = Stage::from_display(value).ok_or_else(|| {
                ApiError::BadRequest(format!(
                    "unknown stage `{value}`; expected one of {}",
                    ALL.iter()
                        .map(|s| s.display())
                        .collect::<Vec<_>>()
                        .join(", ")
                ))
            })?;
            Some(stage)
        }
    };
    let page = match raw.page.as_deref() {
        None => 1,
        Some(v) => v.trim().parse::<u32>().map_err(|_| {
            ApiError::BadRequest("invalid `page` parameter; expected a positive integer".into())
        })?,
    };
    let page_size = match raw.page_size.as_deref() {
        None => DEFAULT_PAGE_SIZE,
        Some(v) => v.trim().parse::<u32>().map_err(|_| {
            ApiError::BadRequest("invalid `pageSize` parameter; expected a positive integer".into())
        })?,
    };
    Ok(ListQuery {
        stage,
        page,
        page_size: page_size.clamp(1, PAGE_SIZE_MAX),
    })
}

// ==================== State + bootstrap ====================

/// Process-wide state. `api_key_hash` mirrors [`Db::set_api_key_hash`] so the audit
/// trail and the write gate agree on one startup decision (§7).
// Router state must be Clone; the audit/lock decisions are made once at boot and
// shared immutably afterwards (Db's pool is internally synchronized).
#[derive(Clone, Debug)]
pub struct AppState {
    pub db: Db,
    /// Raw key for constant-time header comparison; never returned by the API.
    api_key: Option<String>,
    rate: SharedRate,
}

impl AppState {
    fn locked(&self) -> bool {
        self.api_key.is_some()
    }
}

/// Boots state from the environment (used by `dev-server` and every Vercel function):
/// `DATABASE_URL` (default `sqlite:./dev.db`), runs migrations, and hashes
/// `PIPELINE_API_KEY` when set.
pub async fn init_state() -> AppState {
    let url = std::env::var("DATABASE_URL").unwrap_or_else(|_| "sqlite:./dev.db".into());
    let api_key = std::env::var("PIPELINE_API_KEY")
        .ok()
        .filter(|k| !k.is_empty());
    match boot(&url, api_key.as_deref()).await {
        Ok(state) => state,
        Err(e) => {
            // Serverless panics surface as FUNCTION_INVOCATION_FAILED with no body —
            // this line is the only place the real cause shows up (runtime logs).
            eprintln!("DATABASE_URL boot failed for '{url}': {e}");
            panic!("DATABASE_URL connect / migrate failed: see logs");
        }
    }
}

/// Explicit boot: the DB URL and optional API key are arguments, not process-wide
/// environment. The contract tests use this (one SQLite file per test); embedders who
/// don't want env coupling reach for it too. `api_key` is hashed here — the raw value
/// stays in state only for constant-time header comparison.
pub async fn boot(db_url: &str, api_key: Option<&str>) -> Result<AppState, BootError> {
    let mut db = pipeline_db::Db::connect(db_url).await?;
    pipeline_db::migrate(db.pool()).await?;

    let api_key_hash = api_key.map(sha256_hex);
    db.set_api_key_hash(api_key_hash);

    Ok(AppState {
        db,
        api_key: api_key.map(std::string::ToString::to_string),
        rate: Arc::new(StdMutex::new(RateWindow::default())),
    })
}

/// Type-erased boot error — `sqlx` and migration errors are already `Error + Send + Sync`,
/// so callers only need `.expect`/`.unwrap()`.
pub type BootError = Box<dyn std::error::Error + Send + Sync>;

/// Fixed one-minute window per client (§7). Keyed by first `X-Forwarded-For` entry,
/// falling back to "local" for direct hits (dev proxy passes XFF through).
#[derive(Debug, Default)]
struct RateWindow {
    minute: u64,
    counts: HashMap<String, u32>,
}

// The limiter lives behind an `Arc` so cloned router state shares one counter map;
// a plain `Mutex` field would clone into independent locks.
type SharedRate = Arc<StdMutex<RateWindow>>;

impl RateWindow {
    fn allow(&mut self, client: &str) -> bool {
        let now_minute = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs()
            / 60;
        self.allow_at(client, now_minute)
    }

    /// Pure limit check for a given minute — [`allow`] only passes the clock through.
    /// Unit-tested with an injected minute so the cap and rollover can't depend on
    /// wall-clock luck (a minute flip mid-test would otherwise silently mask a bug).
    fn allow_at(&mut self, client: &str, now_minute: u64) -> bool {
        if self.minute != now_minute {
            self.minute = now_minute;
            self.counts.clear();
        }
        let count = self.counts.entry(client.to_owned()).or_insert(0);
        *count += 1;
        *count <= WRITE_RATE_LIMIT_PER_MINUTE
    }
}

// ==================== Middleware (locked mode + rate limit) ====================

async fn guarded_writes(
    State(state): State<AppState>,
    req: Request<Body>,
    next: axum::middleware::Next,
) -> Response {
    if !is_write(req.method()) {
        return next.run(req).await;
    }

    // Rate limit first: a keyless flood should not get through the gate either.
    let client = req
        .headers()
        .get("x-forwarded-for")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.split(',').next())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("local")
        .to_owned();
    if !state
        .rate
        .lock()
        .expect("rate mutex poisoned on first request; unreachable")
        .allow(&client)
    {
        return ApiError::RateLimited.into_response();
    }

    if state.locked() {
        // `locked()` implies the key is present, so unwrap is safe and never panics
        // in practice; we still use `map_or` to keep borrow-checker happy.
        let expected = state.api_key.as_deref().expect("locked mode implies a key");
        let supplied = req
            .headers()
            .get(API_KEY_HEADER)
            .and_then(|v| v.to_str().ok());
        let ok = supplied.is_some_and(|s| const_eq_str(s, expected));
        if !ok {
            return ApiError::Unauthorized(
                "this deployment gates writes; send the configured API key in X-Pipeline-Key"
                    .into(),
            )
            .into_response();
        }
    }

    next.run(req).await
}

fn is_write(method: &Method) -> bool {
    matches!(
        method,
        &Method::POST | &Method::PATCH | &Method::PUT | &Method::DELETE
    )
}

/// Constant-time string equality without a `subtle` dependency. Equal-length inputs
/// are compared with an XOR accumulator to avoid early-exit leaks; the length
/// difference (and only the length) is leaked on mismatch, which is acceptable for
/// this threat model since the key is never returned by any endpoint.
fn const_eq_str(a: &str, b: &str) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut acc = 0u8;
    for (x, y) in a.as_bytes().iter().zip(b.as_bytes()) {
        acc |= x ^ y;
    }
    acc == 0
}

fn sha256_hex(input: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(input.as_bytes());
    hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

// ==================== Handlers (§5 endpoints) ====================

async fn healthz() -> Json<serde_json::Value> {
    Json(serde_json::json!({
        "status": "ok",
        "service": "pipeline-api",
        "version": env!("CARGO_PKG_VERSION")
    }))
}

async fn list_deals(
    State(state): State<AppState>,
    Query(raw): Query<RawListQuery>,
) -> Result<Json<ListResponse>, ApiError> {
    let query = parse_list_query(&raw)?;
    let (rows, total) = deals::list(&state.db, query.stage.as_ref(), query.page, query.page_size)
        .await
        .map_err(|_| ApiError::Internal)?;
    let page_count = if rows.is_empty() {
        0
    } else {
        ((total + query.page_size.saturating_sub(1) as i64) / query.page_size as i64).max(1) as u32
    };
    Ok(Json(ListResponse {
        data: rows.iter().map(DealOut::from).collect(),
        pagination: Pagination {
            page: query.page,
            page_size: query.page_size,
            total: u64::try_from(total).unwrap_or(u64::MAX),
            page_count,
        },
    }))
}

async fn create_deal(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: JsonBody<DealIn>,
) -> Result<Response, ApiError> {
    if let Some(e) = validate_create(&body.0) {
        return Err(e);
    }

    // Idempotent create (§5): a retry with the same key replays the stored response.
    let idem_key = header_trimmed(&headers, IDEMPOTENCY_HEADER);
    if let Some(key) = idem_key {
        let hash = request_hash("POST", "/api/v1/deals", &body.1);
        match idempotency::claim(&state.db, key, &hash)
            .await
            .map_err(|_| ApiError::Internal)?
        {
            idempotency::Claim::Replay(stored) => {
                return Ok(raw_json(StatusCode::CREATED, &stored));
            }
            idempotency::Claim::Fresh => {}
        }
    }

    let deal = deals::insert(
        &state.db,
        &body.0.company,
        &body.0.contact,
        body.0.value_cents,
    )
    .await
    .map_err(|_| ApiError::Internal)?;
    let out = DealOut::from(&deal);
    if let Some(key) = idem_key {
        // `complete` stores the response body for this key only — no hash needed here
        // (the claim above already bound key + request identity).
        idempotency::complete(
            &state.db,
            key,
            &serde_json::to_string(&out).expect("serialize DealOut"),
        )
        .await
        .map_err(|_| ApiError::Internal)?;
    }
    // §5: a fresh create answers 201 with the canonical body (the idempotent replay
    // path above already returns CREATED, so both routes agree).
    Ok((StatusCode::CREATED, Json(out)).into_response())
}

fn validate_create(input: &DealIn) -> Option<ApiError> {
    let mut details = Vec::new();
    if input.company.trim().is_empty() {
        details.push(FieldDetail {
            field: "company".to_owned(),
            reason: "required (non-blank)".into(),
        });
    } else if input.company.chars().count() > COMPANY_MAX_LEN {
        details.push(FieldDetail {
            field: "company".to_owned(),
            reason: format!("must be at most {COMPANY_MAX_LEN} characters"),
        });
    }
    if input.contact.trim().is_empty() {
        details.push(FieldDetail {
            field: "contact".to_owned(),
            reason: "required (non-blank)".into(),
        });
    } else if input.contact.chars().count() > CONTACT_MAX_LEN {
        details.push(FieldDetail {
            field: "contact".to_owned(),
            reason: format!("must be at most {CONTACT_MAX_LEN} characters"),
        });
    }
    details.extend(check_value("valueCents", input.value_cents));
    (!details.is_empty()).then_some(ApiError::Validation(details))
}

async fn patch_deal(
    State(state): State<AppState>,
    axum::extract::Path(id): axum::extract::Path<String>,
    headers: HeaderMap,
    body: JsonBody<DealPatchIn>,
) -> Result<Json<DealOut>, ApiError> {
    let if_match = header_trimmed(&headers, IF_MATCH_HEADER).ok_or(ApiError::BadRequest(
        "If-Match header is required".to_owned(),
    ))?;

    let patch_in = &body.0;
    if patch_in.is_empty() {
        return Err(ApiError::BadRequest(
            "provide at least one field to update".to_owned(),
        ));
    }
    let details = patch_in.validate();
    if !details.is_empty() {
        return Err(ApiError::Validation(details));
    }

    let patch = pipeline_db::deals::DealPatch {
        company: patch_in.company.clone(),
        contact: patch_in.contact.clone(),
        value_cents: patch_in.value_cents,
    };

    match deals::update(&state.db, &id, patch, if_match)
        .await
        .map_err(|_| ApiError::Internal)?
    {
        pipeline_db::deals::UpdateOutcome::Updated(deal) => Ok(Json(DealOut::from(&deal))),
        pipeline_db::deals::UpdateOutcome::Conflict => Err(ApiError::VersionConflict),
        pipeline_db::deals::UpdateOutcome::NotFound => Err(ApiError::NotFound { id }),
    }
}

/// Idempotent soft delete (§5): already-deleted is still 204.
async fn delete_deal(
    State(state): State<AppState>,
    axum::extract::Path(id): axum::extract::Path<String>,
) -> Result<Response, ApiError> {
    match deals::soft_delete(&state.db, &id)
        .await
        .map_err(|_| ApiError::Internal)?
    {
        pipeline_db::deals::DeleteOutcome::Deleted
        | pipeline_db::deals::DeleteOutcome::AlreadyDeleted => Ok(no_content()),
        pipeline_db::deals::DeleteOutcome::NotFound => Err(ApiError::NotFound { id }),
    }
}

async fn get_pipeline(State(state): State<AppState>) -> Result<Json<PipelineResponse>, ApiError> {
    let all = deals::list_all(&state.db)
        .await
        .map_err(|_| ApiError::Internal)?;
    let summary = deals::pipeline_summary(&state.db)
        .await
        .map_err(|_| ApiError::Internal)?;
    Ok(Json(PipelineResponse {
        data: all.iter().map(DealOut::from).collect(),
        summary: summary
            .iter()
            .map(|s| StageSummaryOut {
                stage: s.stage.display().to_string(),
                count: u64::try_from(s.count).unwrap_or(u64::MAX),
                total_cents: s.total_cents,
            })
            .collect(),
    }))
}

/// Forward move (§5). Retry-safe: if another writer already landed the deal on the
/// target stage we answer 200 with current state instead of conflicting.
async fn advance_deal(
    State(state): State<AppState>,
    axum::extract::Path(id): axum::extract::Path<String>,
) -> Result<Json<DealOut>, ApiError> {
    move_to_next_stage(&state, &id).await
}

/// Undo (§5): terminal stages exit via the remembered `from_stage` (Lead fallback),
/// non-terminal stages step back one along the flow.
async fn return_deal(
    State(state): State<AppState>,
    axum::extract::Path(id): axum::extract::Path<String>,
) -> Result<Json<DealOut>, ApiError> {
    let deal = load_live(&state, &id).await?;

    let target = if deal.stage.is_terminal() {
        // Exit path, never the flow walker (§5): remember Where we came from.
        Stage::exit_terminal(deal.stage, deal.from_stage)
    } else {
        deal.stage.previous().map_err(|e| ApiError::Domain {
            code: e.code().to_owned(),
            message: e.to_string(),
        })?
    };

    apply_move(&state, &id, target, &deal.updated_at).await
}

async fn move_to_next_stage(state: &AppState, id: &str) -> Result<Json<DealOut>, ApiError> {
    let deal = load_live(state, id).await?;
    if deal.stage.is_terminal() {
        return Err(ApiError::Domain {
            code: "NOT_ADVANCEABLE".to_owned(),
            message: "cannot advance: deal is already at Won or Lost".into(),
        });
    }
    let target = deal.stage.next().expect("terminal stages handled above");
    apply_move(state, id, target, &deal.updated_at).await
}

async fn load_live(state: &AppState, id: &str) -> Result<pipeline_db::models::Deal, ApiError> {
    deals::get(&state.db, id)
        .await
        .map_err(|_| ApiError::Internal)?
        .ok_or_else(|| ApiError::NotFound { id: id.to_owned() })
}

/// Optimistic move with the just-read `updated_at` as the token. On conflict we refetch:
/// same stage as intended => 200 (someone already made this exact move — retry-safe),
/// anything else => VERSION_CONFLICT (client must reconcile).
async fn apply_move(
    state: &AppState,
    id: &str,
    target: Stage,
    if_match: &str,
) -> Result<Json<DealOut>, ApiError> {
    match deals::move_stage(&state.db, id, target, if_match)
        .await
        .map_err(|_| ApiError::Internal)?
    {
        pipeline_db::deals::UpdateOutcome::Updated(deal) => Ok(Json(DealOut::from(&deal))),
        pipeline_db::deals::UpdateOutcome::NotFound => {
            Err(ApiError::NotFound { id: id.to_owned() })
        }
        pipeline_db::deals::UpdateOutcome::Conflict => {
            let fresh = load_live(state, id).await?;
            if fresh.stage == target {
                Ok(Json(DealOut::from(&fresh)))
            } else {
                Err(ApiError::VersionConflict)
            }
        }
    }
}

// ==================== Small response helpers ====================

fn header_trimmed<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers
        .get(name)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

/// Returns the stored body verbatim with `application/json` (idempotent replay).
fn raw_json(status: StatusCode, body: &str) -> Response {
    axum::response::Response::builder()
        .status(status)
        .header(CONTENT_TYPE, HeaderValue::from_static("application/json"))
        .body(Body::from(body.to_owned()))
        .expect("literal header name is always valid")
}

/// Empty 204 (soft delete success).
fn no_content() -> Response {
    axum::response::Response::builder()
        .status(StatusCode::NO_CONTENT)
        .body(axum::body::Body::empty())
        .expect("empty response never fails")
}

/// SHA-256 of the canonical request identity for an idempotency claim (§4 schema).
fn request_hash(method: &str, path: &str, body: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(method.as_bytes());
    hasher.update(b" ");
    hasher.update(path.as_bytes());
    hasher.update(b"\0");
    hasher.update(body);
    format!("{:x}", hasher.finalize())
}

// ==================== Router (§9 Phase 4) ====================

pub fn app(state: AppState) -> Router {
    Router::new()
        .route("/api/v1/healthz", get(healthz))
        .route("/api/v1/deals", get(list_deals).post(create_deal))
        .route("/api/v1/deals/{id}", patch(patch_deal).delete(delete_deal))
        .route("/api/v1/pipeline", get(get_pipeline))
        .route("/api/v1/deals/{id}/advance", post(advance_deal))
        .route("/api/v1/deals/{id}/return", post(return_deal))
        .with_state(state.clone())
        .layer(axum::middleware::from_fn_with_state(state, guarded_writes))
}

// ==================== Unit tests (§8.3): the pure-logic guards ====================
//
// The HTTP contract itself lives in `tests/api_contract.rs`; these pin the pieces
// that can't be reached from outside the module — the rate window arithmetic, query
// parsing, and the retry-safe conflict recovery in [`apply_move`].

#[cfg(test)]
mod tests {
    use super::*;

    /// Distinct temp DB path per test — `cargo test` runs these concurrently.
    fn next_db_url(name: &str) -> String {
        static SEQ: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        format!(
            "sqlite:/tmp/pipeline-unit-{name}-{seq}-{}.db",
            std::process::id()
        )
    }

    #[test]
    fn rate_window_caps_writes_per_minute_and_resets_on_rollover() {
        let mut window = RateWindow::default();
        for n in 0..WRITE_RATE_LIMIT_PER_MINUTE {
            assert!(
                window.allow_at("local", 1),
                "write #{n} should fit under the cap"
            );
        }
        // The very next write inside the same minute is rejected.
        assert!(!window.allow_at("local", 1));
        // Buckets are per-client, so another client is unaffected.
        assert!(window.allow_at("203.0.113.9", 1));
        // A rollover clears everyone's counters.
        assert!(window.allow_at("local", 2), "minute 2 starts fresh");
    }

    #[test]
    fn parse_list_query_defaults_clamps_and_rejects() {
        let q = parse_list_query(&RawListQuery::default()).expect("defaults must parse");
        assert_eq!(q.stage, None);
        assert_eq!(q.page, 1);
        assert_eq!(q.page_size, DEFAULT_PAGE_SIZE);

        // Oversized page size clamps to the ceiling instead of blowing up memory.
        let q = parse_list_query(&RawListQuery {
            stage: None,
            page: Some("7".into()),
            page_size: Some("5000".into()),
        })
        .expect("oversized size clamps instead of failing");
        assert_eq!(q.page, 7);
        assert_eq!(q.page_size, PAGE_SIZE_MAX);

        // Wire stage names round-trip into the enum.
        let q = parse_list_query(&RawListQuery {
            stage: Some("Qualified".into()),
            ..RawListQuery::default()
        })
        .expect("known stage name must parse");
        assert_eq!(q.stage, Some(pipeline_core::Stage::Qualified));

        // Every bad input is a structured 400 — never a panic or axum's default body.
        let err = parse_list_query(&RawListQuery {
            stage: Some("Gold".into()),
            ..RawListQuery::default()
        })
        .unwrap_err();
        assert_eq!(err.code(), "BAD_REQUEST");

        let err = parse_list_query(&RawListQuery {
            page: Some("abc".into()),
            ..RawListQuery::default()
        })
        .unwrap_err();
        assert_eq!(err.code(), "BAD_REQUEST");

        // Negative size parses as a huge u32 and clamps, not errors; `page=0` is floored
        // upstream (saturating_sub) rather than rejected here.
        let q = parse_list_query(&RawListQuery {
            page_size: Some("-1".into()),
            ..RawListQuery::default()
        })
        .ok();
        assert!(q.is_none(), "`-1` fails to parse as u32 and must 400");
    }

    #[test]
    fn const_eq_str_detects_mismatch_without_leaking_content() {
        assert!(const_eq_str("secret-key", "secret-key"));
        assert!(!const_eq_str("secret-key", "secret-keeY"), "case matters");
        assert!(
            !const_eq_str("secret-key", "secret-ke"),
            "length mismatch rejected"
        );
    }

    #[test]
    fn sha256_hex_matches_known_vector() {
        // FIPS 180-4 test vector for the empty input.
        assert_eq!(
            sha256_hex(""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
    }

    /// The retry-safe branch of [`apply_move`]: when a concurrent writer already landed
    /// the move, we answer 200 with current state instead of a conflict (§5). A second
    /// writer moving to a *different* stage must still be a VERSION_CONFLICT.
    #[tokio::test]
    async fn apply_move_recovers_when_already_at_target_stage() {
        let state = boot(&next_db_url("advance-conflict"), None)
            .await
            .expect("boot failed");
        let deal = pipeline_db::deals::insert(&state.db, "Acme Corp", "Sam Lee", 500_000)
            .await
            .expect("insert failed");
        let target = Stage::Qualified;

        // A concurrent writer lands the move first and bumps `updated_at`.
        let outcome = pipeline_db::deals::move_stage(&state.db, &deal.id, target, &deal.updated_at)
            .await
            .expect("first move failed");
        assert!(matches!(
            outcome,
            pipeline_db::deals::UpdateOutcome::Updated(_)
        ));

        // Replay of the same move with a stale token: the refetch sees we're already at
        // the target, so this is the retry-safe 200 path — not VERSION_CONFLICT.
        let replay = apply_move(&state, &deal.id, target, "2020-01-01T00:00:00Z")
            .await
            .expect("already-at-target must resolve as success, not conflict");
        assert_eq!(replay.0.stage, "Qualified");

        // A conflicting move to a different stage is still rejected outright.
        let err = apply_move(&state, &deal.id, Stage::Lead, "2020-01-01T00:00:00Z")
            .await
            .expect_err("stale token against a divergent stage must conflict");
        assert_eq!(err.code(), "VERSION_CONFLICT");
    }
}
