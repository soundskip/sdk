#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
cargo fmt --check
cargo clippy --locked --target wasm32-unknown-unknown -- -D warnings
npm ci --ignore-scripts
npm run build
npm test
npm run test:types
npm run example
