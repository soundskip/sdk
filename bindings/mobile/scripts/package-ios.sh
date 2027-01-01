#!/usr/bin/env bash
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
[[ "$(uname -s)" == Darwin ]] || { echo "iOS packaging requires macOS and Xcode" >&2; exit 1; }
export CARGO_TARGET_DIR="$ROOT/target"
export IPHONEOS_DEPLOYMENT_TARGET="${IPHONEOS_DEPLOYMENT_TARGET:-13.0}"
"$ROOT/scripts/generate.sh" swift
for target in aarch64-apple-ios aarch64-apple-ios-sim x86_64-apple-ios; do
  cargo build --locked --manifest-path "$ROOT/Cargo.toml" --release --lib --target "$target"
done
OUT="$ROOT/build/ios"
mkdir -p "$OUT/headers" "$OUT/simulator"
cp "$ROOT/build/generated/swift/SoundskipMobileFFI.h" "$OUT/headers/"
cp "$ROOT/build/generated/swift/SoundskipMobileFFI.modulemap" "$OUT/headers/module.modulemap"
lipo -create "$ROOT/target/aarch64-apple-ios-sim/release/libsoundskip_mobile.a" \
  "$ROOT/target/x86_64-apple-ios/release/libsoundskip_mobile.a" -output "$OUT/simulator/libsoundskip_mobile.a"
rm -rf "$OUT/SoundskipMobileFFI.xcframework"
xcodebuild -create-xcframework \
  -library "$ROOT/target/aarch64-apple-ios/release/libsoundskip_mobile.a" -headers "$OUT/headers" \
  -library "$OUT/simulator/libsoundskip_mobile.a" -headers "$OUT/headers" \
  -output "$OUT/SoundskipMobileFFI.xcframework"
cp "$ROOT/build/generated/swift/SoundskipMobile.swift" "$OUT/"
