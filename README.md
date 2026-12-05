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
| `api/api.rs` | Production catch-all function — mounts the same router/state as dev-server (Phase 6) |
| `frontend/e2e/` + `frontend/scripts/e2e-local.sh` | Playwright e2e journey (§9 Phase 6) + local full-stack runner (Phase 6) |
| `.github/workflows/` | `ci.yml` (all gates below) + manual-trigger `deploy-e2e.yml` against a preview URL |

## Local development

```bash
cargo check --all-targets        # zero warnings is the bar
cargo run --bin dev-server       # /api/v1/healthz on :3000 (PORT env overrides)
pnpm -C frontend dev             # Vite on :5173, proxies /api -> localhost:3000
pnpm -C frontend test            # Vitest: stage rules, optimistic reducer, board smoke
pnpm -C frontend build           # tsc + vite production build
node frontend/scripts/check-dist.mjs frontend/dist   # no secrets/patterns in the shipped bundle
./frontend/scripts/e2e-local.sh                      # boot API + Vite on a fresh temp DB, run both Playwright specs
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

## Phase 6 deploy runbook (account-bound; the checkpoint for this phase)

Local automation is done and green — `e2e-local.sh` boots dev-server + Vite on a
fresh temp SQLite DB, runs both specs at iPhone-13 viewport, and asserts the audit
row in `deal_events` (`CREATED` + `ADVANCED Lead → Qualified`). What remains needs
your Vercel/Neon account:

```bash
# 1. Provision Neon (or reuse) and grab the pooled connection string.
#    Migrations already live in crates/db/migrations/0001_init.sql — valid on both
#    engines; CI dry-runs them every push.

# 2. Attach Vercel (CLI needs login; anonymous deploys are blocked).
npm i -g vercel && vercel login
cd pipeline-app
vercel link
vercel env add DATABASE_URL          # Development + Production → Neon string
vercel env add PIPELINE_API_KEY      # prod write gate (§7); off in dev
vercel deploy --yes                  # preview
```

**If the combined Cargo+Vite `buildCommand` fights the runtime on cloud build**, use
the prebuilt fallback: commit a release binary of `api` (linux static, `x86_64-unknown-linux-musl`)
of the catch-all function and switch `vercel.json` to serve it — Option B is a
deploy-config swap, not a code change (§10).

Once preview is live:

```bash
curl https://<PREVIEW_URL>/api/health        # Rust runtime smoke
curl https://<PREVIEW_URL>/api/api/v1/pipeline   # through the function rewrite
git push                                    # or: trigger deploy-e2e.yml manually
# GitHub Actions → "Preview E2E" → input the preview URL (no trailing slash)
```

The e2e workflow runs the same two specs plus the p95 GET `/pipeline` probe against
the deployment. Phone pass (§9 checkpoint) is manual: open the preview URL on your
phone, tap through advance/back, confirm totals and 44px targets.

### Local Phase 6 loop (verified this phase)

```bash
cd frontend && pnpm test        # 16/16 vitest (e2e/ excluded from vitest's include)
cd frontend && ./scripts/e2e-local.sh   # needs clean ports 3000 + 5173; see script header
```

Known gotchas caught here, so you don't have to rediscover them:
- `pnpm exec` only resolves bins inside a package that declares them — there is no
  root `package.json`, so any pnpm/npm command must run from `frontend/` (the
  script handles this; call it, never copy its lines).
- Playwright device descriptors (`devices['iPhone 13']`) default to **webkit**.
  The config pins `browserName: 'chromium'` — webkit-on-CI-Linux is neither real
  Safari nor installed in our workflows.
