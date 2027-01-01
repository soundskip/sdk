#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
version=0.2.108
if [ "$(wasm-bindgen --version)" != "wasm-bindgen $version" ]; then
    echo "Install wasm-bindgen-cli $version; see README.md" >&2
    exit 1
fi
target_dir="$PWD/target"
cargo build --locked --release --target wasm32-unknown-unknown --target-dir "$target_dir" --manifest-path Cargo.toml
mkdir -p pkg/browser/wasm
wasm-bindgen "$target_dir/wasm32-unknown-unknown/release/soundskip_web.wasm" \
    --target web --out-dir pkg/browser/wasm --out-name soundskip_web
cp js/index.js js/index.d.ts pkg/browser/
printf '%s\n' '{"type":"module","exports":{".":{"types":"./index.d.ts","import":"./index.js"}}}' \
    > pkg/browser/package.json
