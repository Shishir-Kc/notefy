#!/usr/bin/env bash
# Local sharing test: mock B2 + the Worker (wrangler dev) + Notefy wired to them.
# Nothing touches your real ~/.config/notefy or Backblaze; all state lives in dev/.
#   dev/share-local.sh [vault]     default vault: dev/vault
# Ctrl+C (or closing Notefy) stops everything. Bucket files: dev/.local-b2/notefy/<user>/<vault>/...
set -euo pipefail
cd "$(dirname "$0")/.."
ROOT=$PWD
VAULT=$(realpath -m "${1:-dev/vault}")
WORKER=http://localhost:8787

[ -d backend/node_modules ] || (cd backend && npm install)
# the Worker's dev secrets (fake B2 keys: the mock doesn't check them)
printf 'B2_BUCKET=notefy\nB2_KEY_ID=dev\nB2_APP_KEY=dev\n' > backend/.dev.vars
# Notefy keeps its access token here instead of ~/.config, and checks codes with the local Worker
export XDG_CONFIG_HOME=$ROOT/dev/.config
mkdir -p "$XDG_CONFIG_HOME/notefy" "$VAULT"
export NOTEFY_BACKEND=$WORKER

if curl -s -o /dev/null "$WORKER/"; then echo "port 8787 is already in use: stop the other wrangler dev first" >&2; exit 1; fi

(cd backend && npx wrangler d1 migrations apply DB --local >/dev/null)
CODE=$(cd backend && node invite.mjs --local)

# stop the mock and wrangler (and their children) however the script ends
trap 'trap - EXIT INT TERM; kill 0' EXIT INT TERM
node dev/mock-b2.mjs dev/.local-b2 9000 2>&1 | sed 's/^/[b2] /' &
# --host: else it answers as the real domain, and Notefy refuses those addresses
(cd backend && npx wrangler dev --port 8787 --host localhost:8787 --upstream-protocol http --var B2_ENDPOINT:http://127.0.0.1:9000) 2>&1 | sed 's/^/[worker] /' &
until curl -s -o /dev/null "$WORKER/"; do sleep 0.5; done

echo "Worker ready on $WORKER — opening Notefy on $VAULT"
echo "First time: ⋯ menu → Invitation code…, enter $CODE — then ⋯ menu → Share…"
cargo run -- "$VAULT"
