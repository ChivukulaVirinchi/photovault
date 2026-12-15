#!/usr/bin/env bash
# The checks a push must pass: the core of .github/workflows/ci.yml.
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT_DIR"

step() {
  printf "\n==> %s\n" "$1"
}

require_cmd() {
  if ! command -v "$1" >/dev/null 2>&1; then
    echo "Missing required command: $1" >&2
    exit 1
  fi
}

require_cmd cargo
require_cmd npm

step "Rust format"
cargo fmt --all --check

step "Frontend dependencies"
npm ci --prefix src-ui

step "Frontend type check"
npm run check --prefix src-ui

step "Frontend tests"
npm run test --prefix src-ui

step "Frontend build"
npm run build --prefix src-ui

step "Rust clippy"
cargo clippy --all-targets -p smriti -p smriti-tauri -- -D warnings

step "Rust tests"
cargo test -p smriti -p smriti-tauri
