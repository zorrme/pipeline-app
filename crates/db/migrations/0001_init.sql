-- 0001_init.sql — the single, engine-neutral migration set (spec §4).
--
-- Rules this file must satisfy (verified in CI on both engines):
--   * TEXT for ids/timestamps: ISO-8601 UTC strings sort lexicographically, which
--     doubles as an optimistic-lock version column (`updated_at` = If-Match token).
--   * value_cents BIGINT: the spec sketch says INTEGER, but 1e12 cents overflows
--     Postgres' i32 INTEGER; SQLite stores either name as 64-bit integers. The CHECK
--     below is what actually enforces §7's bounds — both engines keep it verbatim.
--   * No dialect-specific syntax: no `CREATE INDEX IF NOT EXISTS ... CONCURRENTLY`,
--     no partial indexes, no generated columns.
--
-- Run via sqlx's Migrator (see lib.rs), tracked in __sqlx_migrations on both engines.

CREATE TABLE deals (
  id           TEXT PRIMARY KEY,
  company      TEXT NOT NULL CHECK (LENGTH(company) BETWEEN 1 AND 200),
  contact      TEXT NOT NULL CHECK (LENGTH(contact) BETWEEN 1 AND 100),
  value_cents  BIGINT NOT NULL CHECK (value_cents >= 0 AND value_cents <= 1000000000000),
  stage        TEXT NOT NULL CHECK (stage IN ('Lead', 'Qualified', 'Proposal', 'Won', 'Lost')),
  from_stage   TEXT,          -- last non-terminal stage remembered for "Return"
  deleted_at   TEXT,          -- soft-delete marker; NULL = live
  created_at   TEXT NOT NULL,
  updated_at   TEXT NOT NULL
);

CREATE INDEX deals_list_idx ON deals (stage, deleted_at);

CREATE TABLE deal_events (
  id           TEXT PRIMARY KEY,
  deal_id      TEXT NOT NULL REFERENCES deals(id) ON DELETE CASCADE,
  event        TEXT NOT NULL CHECK (event IN ('CREATED', 'ADVANCED', 'RETURNED', 'UPDATED', 'DELETED')),
  from_stage   TEXT,          -- NULL for CREATED
  to_stage     TEXT,          -- NULL for DELETED
  api_key_hash TEXT,          -- SHA-256 hex of the acting key; NULL when auth-free
  at           TEXT NOT NULL
);

CREATE INDEX deal_events_deal_idx ON deal_events (deal_id, at);

CREATE TABLE api_idempotency_keys (
  key          TEXT PRIMARY KEY,
  request_hash TEXT NOT NULL,
  response_json TEXT NOT NULL,
  expires_at   TEXT           -- ISO-8601 UTC; swept on claim
);