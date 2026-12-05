# Pipeline Tracker

Full-stack sales pipeline tracker (see `../spec.md` for the approved spec & plan).

## Layout

| Path | What it is |
|---|---|
| `api/` | Vercel Rust-runtime function entry points (`health`, `db-ping`) |
| `src/lib.rs` | The real §5 API: router, contract handlers, locked-mode + rate-limit middleware (`pipeline_api::app`) |
| `src/server.rs` | Local dev server (`dev-server` bin) mounting the same router on :3000 |
| `crates/core/` | Pure domain logic — stage state machine, money (Phase 2) |
| `crates/db/` | sqlx persistence — migrations, repositories, audit events (Phase 3) |
| `frontend/` | React 19 + Vite board UI (§9 Phase 5): same-origin client, optimistic state, Vitest suite |

## Local development

```bash
cargo check --all-targets        # zero warnings is the bar
cargo run --bin dev-server       # /api/v1/healthz on :3000 (PORT env overrides)
pnpm -C frontend dev             # Vite on :5173, proxies /api -> localhost:3000
pnpm -C frontend test            # Vitest: stage rules, optimistic reducer, board smoke
pnpm -C frontend build           # tsc + vite production build
node frontend/scripts/check-dist.mjs frontend/dist   # no secrets/patterns in the shipped bundle
```

## Phase 1 deployment spike (run on your machine/account)

The Vercel Rust runtime is beta; before committing to it we measure it with this
throwaway deploy. `vercel` CLI is not installed in the dev sandbox, so these steps
are yours:

```bash
npm i -g vercel && vercel login    # browser auth prompt
cd pipeline-app
vercel link                        # attach the repo to a Vercel project
vercel env add DATABASE_URL        # paste your Neon connection string (Development + Production)
vercel deploy --yes                # preview deployment
```

Then, while the preview is live:

```bash
curl https://<PREVIEW_URL>/api/health     -> {"status":"ok",...}
curl https://<PREVIEW_URL>/api/db-ping    -> {"ok":true,"backend":"postgres",...} with latency_ms
```

Record for the checkpoint: cold-start latency of first `db-ping`, warm second call,
and whether the sqlx->Neon round-trip completes from inside a serverless function.
If anything fights the runtime, we switch to Option B (container host) — no code change required.

## Phase 5 smoke loop (done locally on 2026-12-05)

```bash
cargo run --bin dev-server &                     # API on :3000
curl http://localhost:3000/api/v1/healthz       # {"service":"pipeline-api","status":"ok",...}
PNPM dev in frontend/                            # Vite on :5173, /api -> :3000
curl http://localhost:5173/api/v1/healthz        # same JSON — proves the proxy is wired
curl http://localhost:5173/api/v1/pipeline       # zero-filled envelope (5 stages)
```

Write-path round-trip through the proxy (verified): POST `/api/v1/deals` with an
`Idempotency-Key` header returns the created deal (camelCase `valueCents` — snake_case
payloads get a `VALIDATION_ERROR` envelope), DELETE returns 204. Note: GET-by-id is
not a route in the §5 contract (405); the UI re-fetches `/pipeline` instead.
