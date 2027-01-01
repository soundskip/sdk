#!/usr/bin/env bash
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
export CARGO_TARGET_DIR="$ROOT/target"
mkdir -p "$ROOT/build"
cargo fmt --manifest-path "$ROOT/Cargo.toml" --check
cargo clippy --locked --manifest-path "$ROOT/Cargo.toml" --all-features --all-targets -- -D warnings
cargo test --locked --manifest-path "$ROOT/Cargo.toml"
cargo test --locked --manifest-path "$ROOT/Cargo.toml" --all-features
cargo tree --locked --manifest-path "$ROOT/Cargo.toml" --edges normal --prefix none > "$ROOT/build/runtime-dependencies.txt"
if grep -E '^(ureq|reqwest|rustls|openssl|native-tls|tokio|uniffi_bindgen|cargo_metadata) ' "$ROOT/build/runtime-dependencies.txt"; then
  echo "Unexpected networking or generator dependency in mobile runtime" >&2
  exit 1
fi
