#!/usr/bin/env bash
set -euo pipefail

DB_PATH="${SENTINEL_DB:-/tmp/corpus.duckdb}"
mkdir -p "$(dirname "$DB_PATH")" /tmp/sentinel-jobs

# Download corpus from Cloudflare R2 (or GitHub Release) if not already on disk.
if [ ! -f "$DB_PATH" ] && [ -n "${CORPUS_URL:-}" ]; then
  echo "[boot] downloading corpus from CORPUS_URL..."
  if [[ "$CORPUS_URL" == *.zst ]]; then
    curl -fsSL "$CORPUS_URL" -o "${DB_PATH}.zst"
    zstd -d -f "${DB_PATH}.zst" -o "$DB_PATH"
    rm -f "${DB_PATH}.zst"
  elif [[ "$CORPUS_URL" == *.gz ]]; then
    curl -fsSL "$CORPUS_URL" -o "${DB_PATH}.gz"
    gzip -dc "${DB_PATH}.gz" > "$DB_PATH"
    rm -f "${DB_PATH}.gz"
  else
    curl -fsSL "$CORPUS_URL" -o "$DB_PATH"
  fi
  echo "[boot] corpus ready: $(ls -lh "$DB_PATH")"
fi

export SENTINEL_DB="$DB_PATH"
export SENTINEL_API="http://127.0.0.1:8080"
export SENTINEL_API_ADDR="127.0.0.1:8080"

# Start sentinel-api (which spawns sentinel-mcp over stdio) internally on 127.0.0.1:8080.
/usr/local/bin/sentinel-api &
API_PID=$!

for _ in $(seq 1 30); do
  if curl -sf http://127.0.0.1:8080/v1/health >/dev/null 2>&1; then
    echo "[boot] sentinel-api healthy"
    break
  fi
  sleep 1
done

# Start SvelteKit on Render's public PORT.
export HOST="0.0.0.0"
export PORT="${PORT:-3000}"
echo "[boot] starting SvelteKit on ${HOST}:${PORT}"
exec node /app/web/build
