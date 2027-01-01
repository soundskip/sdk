#!/usr/bin/env bash
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
: "${ANDROID_NDK_HOME:?Set ANDROID_NDK_HOME to an installed Android NDK}"
export CARGO_TARGET_DIR="$ROOT/target"
"$ROOT/scripts/generate.sh" kotlin
cargo ndk --platform 23 -t arm64-v8a -t armeabi-v7a -t x86_64 -o "$ROOT/build/android/jniLibs" \
  build --locked --manifest-path "$ROOT/Cargo.toml" --release --lib
mkdir -p "$ROOT/build/android/kotlin/org/soundskip/mobile"
cp "$ROOT/build/generated/kotlin/org/soundskip/mobile/soundskip_mobile.kt" \
  "$ROOT/build/android/kotlin/org/soundskip/mobile/"
