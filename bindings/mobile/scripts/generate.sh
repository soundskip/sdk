#!/usr/bin/env bash
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
export CARGO_TARGET_DIR="$ROOT/target"
case "$(uname -s)" in
  Darwin) LIB="$CARGO_TARGET_DIR/release/libsoundskip_mobile.dylib" ;;
  Linux) LIB="$CARGO_TARGET_DIR/release/libsoundskip_mobile.so" ;;
  *) echo "Generation requires a Linux or macOS host" >&2; exit 1 ;;
esac
LANGUAGE="${1:-all}"
case "$LANGUAGE" in kotlin|swift|all) ;; *) echo "Usage: $0 [kotlin|swift|all]" >&2; exit 1 ;; esac
cargo build --locked --manifest-path "$ROOT/Cargo.toml" --release --lib
for language in kotlin swift; do
  if [[ "$LANGUAGE" == all || "$LANGUAGE" == "$language" ]]; then
    cargo run --locked --manifest-path "$ROOT/Cargo.toml" --features bindgen --bin uniffi-bindgen -- \
      generate --library "$LIB" --language "$language" --config "$ROOT/bindgen.toml" \
      --out-dir "$ROOT/build/generated/$language" --no-format
  fi
done
