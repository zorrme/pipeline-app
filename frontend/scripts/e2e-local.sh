#!/usr/bin/env bash
# Local Phase 6 e2e: boots the exact stack CI uses (dev-server + Vite with /api proxy),
# runs the Playwright journey on a fresh temp SQLite, then asserts the audit row exists
# (§9 Phase 6 "audit row exists" — deal_events has no HTTP surface by design).
#
# Usage: frontend/scripts/e2e-local.sh   (pass extra args straight to `playwright test`)
set -euo pipefail

cd "$(dirname "$0")/../.." # repo root
DB="/tmp/pipeline-e2e-$$.db"
rm -f "$DB"

API_PID='' VITE_PID=''
cleanup() { kill $API_PID 2>/dev/null || true; kill $VITE_PID 2>/dev/null || true; }
trap cleanup EXIT

# Deterministic e2e requires fresh ports; a stale listener (e.g. a leftover dev
# server) would silently serve old state and make results lie.
port_busy() { lsof -iTCP:"$1" -sTCP:LISTEN -t >/dev/null 2>&1; }
if port_busy 3000 || port_busy 5173; then
  echo 'Port 3000 and/or 5173 already in use — stop the stray servers first:' >&2
  lsof -iTCP:3000 -sTCP:LISTEN -P 2>&1 || true
  lsof -iTCP:5173 -sTCP:LISTEN -P 2>&1 || true
  exit 1
fi

# --- API (fresh temp DB so ./dev.db and real data are untouched) ------------------
echo "→ starting dev-server (sqlite:$DB) ..."
DATABASE_URL="sqlite:$DB" nohup cargo run --bin dev-server >/tmp/pipeline-e2e-api.log 2>&1 &
API_PID=$!
for i in $(seq 1 90); do
  curl -sf http://localhost:3000/api/v1/healthz >/dev/null 2>&1 && break
  sleep 1
done
curl -sf http://localhost:3000/api/v1/healthz >/dev/null || { echo 'API failed to start (90s)'; tail -20 /tmp/pipeline-e2e-api.log; exit 1; }

# Wait for cargo dev-server's OWN build too (first run compiles the whole workspace).
for i in $(seq 1 60); do
  [ -f /tmp/pipeline-e2e-api.log ] && grep -q 'listening' /tmp/pipeline-e2e-api.log && break
  sleep 2
done

# --- frontend (Vite dev server proxies /api, same as prod is same-origin) ----------
echo "→ starting vite dev on :5173 ..."
# pnpm resolves bins only inside the package that declares them; there is no
# root package.json, so both pnpm invocations must run from frontend/.
cd frontend
echo "  (cwd: $(pwd) — pnpm exec needs the frontend package context)"
nohup pnpm exec vite dev --port 5173 >/tmp/pipeline-e2e-vite.log 2>&1 &
VITE_PID=$!
for i in $(seq 1 60); do
  curl -sf http://localhost:5173/ >/dev/null 2>&1 && break
  sleep 1
done
curl -sf http://localhost:5173/ >/dev/null || { echo 'Vite failed to start'; tail -20 /tmp/pipeline-e2e-vite.log; exit 1; }

# --- e2e + audit assertion -------------------------------------------------------
E2E_BASE_URL=http://localhost:5173 pnpm exec playwright test "$@"

echo "→ audit rows (deal_events, Qualified deals):"
sqlite3 "$DB" \
  "SELECT e.event || ' ' || COALESCE(e.from_stage,'—') || ' → ' || COALESCE(e.to_stage,'—') || ' @' || e.at
     FROM deal_events e JOIN deals d ON d.id = e.deal_id
     WHERE d.stage = 'Qualified' ORDER BY e.at" | tail -5

echo "→ logs: /tmp/pipeline-e2e-api.log /tmp/pipeline-e2e-vite.log"
