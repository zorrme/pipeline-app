# Pipeline Tracker

Full-stack sales pipeline tracker (see `../spec.md` for the approved spec & plan).

## Layout

| Path | What it is |
|---|---|
| `api/` | Vercel Rust-runtime serverless functions (`health`, `db-ping`) |
| `crates/core/` | Pure domain logic — stage state machine, money (Phase 2) |
| `crates/db/` | sqlx persistence — migrations, repositories, audit events (Phase 3) |
| `src/server.rs` | Local dev server (`dev-server` bin) standing in for the API during frontend dev |
| `frontend/` | React 19 + Vite (board UI lands in Phase 5) |

## Local development

```bash
cargo check --all-targets        # zero warnings is the bar
cargo run --bin dev-server       # /api/v1/healthz on :3000 (PORT env overrides)
pnpm -C frontend dev             # Vite on :5173, proxies /api -> localhost:3000
pnpm -C frontend build           # tsc + vite production build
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
