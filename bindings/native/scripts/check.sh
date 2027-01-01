#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
target="${CARGO_TARGET_DIR:-$PWD/target}"
mkdir -p "$target"
target="$(cd "$target" && pwd)"
cargo fmt --check
cargo clippy --locked --all-targets --target-dir "$target" -- -D warnings
cargo test --locked --target-dir "$target"
cargo build --locked --target-dir "$target"
case "$(uname -s)" in
  Linux|Darwin) ;;
  *) echo "C smoke script supports Linux and macOS; compile consumer.c manually on other hosts" >&2; exit 1 ;;
esac
"${CC:-cc}" -std=c11 -Wall -Wextra -Werror ${CFLAGS:-} tests/consumer.c -I include \
  -L "$target/debug" -lsoundskip_native "-Wl,-rpath,$target/debug" \
  ${LDFLAGS:-} -o "$target/c-consumer"
"$target/c-consumer"
