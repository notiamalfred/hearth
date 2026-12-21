#!/usr/bin/env bash
# Hearth clean-room, secret, and dependency guard for the OpenAI-backed app.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"
fail=0

note() { printf '%s\n' "$*"; }
bad() { printf 'FAIL: %s\n' "$*" >&2; fail=1; }

# 1. No copied target-app internals/URLs in app code/assets.
if grep -RInE --exclude-dir=target --exclude-dir=docs --exclude='*.lock' --exclude='cleanroom-check.sh' \
  '(/usr/lib/chatgpt|oaistatic|oaiusercontent|chatgpt\.com/backend-api)' \
  src assets tests tools Cargo.toml README.md 2>/dev/null; then
  bad "reference to installed target app internals/URLs found in app code"
else
  note "ok: no target-app internals/URLs in app code/assets"
fi

# 2. No committed secrets (API keys, secrets files, env files).
if find . -path ./target -prune -o -type f \( -name '.env' -o -name '.env.*' -o -name 'secrets.json' -o -name '*.pem' -o -name '*.key' \) -print | grep -q .; then
  bad "secret-like file found in repo"
else
  note "ok: no secret-like files in repo"
fi
# Test fixtures must use the explicit `sk-test-` sentinel so real-looking keys are still caught.
secret_matches="$(grep -RInHoE --exclude-dir=target --exclude-dir=docs --exclude='*.lock' --exclude='cleanroom-check.sh' \
  '(sk-[A-Za-z0-9_-]{20,}|OPENAI_API_KEY[[:space:]]*=[[:space:]]*["'"'"'][^"'"'"']+|[Aa]uthorization:[[:space:]]*["'"'"']?[Bb]earer[[:space:]]+[A-Za-z0-9._-]{20,})' \
  src assets tests tools Cargo.toml README.md 2>/dev/null || true)"
bad_matches="$(printf '%s\n' "$secret_matches" | grep -v 'sk-test-' | grep -v '^$' || true)"
if [ -n "$bad_matches" ]; then
  printf '%s\n' "$bad_matches"
  bad "possible hard-coded API key/secret in repo"
else
  note "ok: no hard-coded API keys/secrets in repo (test fixtures use sk-test- sentinel)"
fi
for ignored in '.env' 'secrets.json'; do
  if ! grep -qF "$ignored" .gitignore 2>/dev/null; then
    bad ".gitignore missing $ignored"
  fi
done

# 3. No non-Rust frontend/runtime files in the app tree.
if find src assets -type f \( -name '*.js' -o -name '*.mjs' -o -name '*.ts' -o -name '*.tsx' -o -name '*.jsx' \
  -o -name '*.html' -o -name '*.css' -o -name '*.py' -o -name '*.wasm' \) | grep -q .; then
  bad "non-Rust frontend/runtime file found in src/ or assets/"
else
  note "ok: Rust-only src/ and assets/"
fi

# 4. No telemetry/analytics or webview crates; network crates are allowed for the official API.
if grep -nEi '^\s*(tauri|wry|sentry|segment|mixpanel|posthog|amplitude|opentelemetry|metrics-exporter|datadog|newrelic)\s*=' Cargo.toml; then
  bad "forbidden webview/telemetry crate in Cargo.toml"
else
  note "ok: no webview/telemetry crate in Cargo.toml"
fi

# 5. Repo must not contain raw REA extracts or target app assets.
if find . -path ./target -prune -o -type f \( -name '*.asar' -o -name 'app-server-host*' -o -name 'webview*' \) -print | grep -q .; then
  bad "raw target artifacts/extracts found in repo"
else
  note "ok: no raw target artifacts in repo"
fi

# 6. Dependency tree audit (online or offline): fail on cargo errors; reject telemetry/webview crates.
if command -v cargo >/dev/null 2>&1 && [ -f Cargo.lock ]; then
  if ! tree_out="$(cargo tree --offline --prefix none 2>&1)"; then
    bad "cargo tree --offline failed; cannot audit dependency tree"
  elif printf '%s\n' "$tree_out" | awk '{print $1}' | sort -u | \
    grep -E '^(tauri|wry|sentry|sentry-core|sentry-types|posthog-rs|mixpanel|opentelemetry|opentelemetry_sdk)$'; then
    bad "forbidden webview/telemetry crate found in dependency tree"
  else
    note "ok: dependency tree has no forbidden webview/telemetry crates"
  fi
else
  note "skip: Cargo.lock not present yet"
fi

if [ "$fail" -ne 0 ]; then
  echo "cleanroom-check: FAILED" >&2
  exit 1
fi
echo "cleanroom-check: PASSED"
