#!/usr/bin/env bash
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
"$ROOT/scripts/generate.sh" swift
python3 "$ROOT/scripts/fixtures.py" "$ROOT/build/fixtures"
GEN="$ROOT/build/generated/swift"
OUT="$ROOT/build/swift"
mkdir -p "$OUT"
case "$(uname -s)" in Darwin) EXT=dylib ;; Linux) EXT=so ;; esac
swiftc -swift-version 6 -warnings-as-errors -emit-library -emit-module -module-name SoundskipMobile \
  -I "$GEN" -Xcc "-fmodule-map-file=$GEN/SoundskipMobileFFI.modulemap" \
  "$GEN/SoundskipMobile.swift" -L "$ROOT/target/release" -lsoundskip_mobile \
  -emit-module-path "$OUT/SoundskipMobile.swiftmodule" -o "$OUT/libSoundskipMobile.$EXT"
swiftc -swift-version 6 -warnings-as-errors -parse-as-library "$ROOT/examples/swift/Smoke.swift" -I "$OUT" -I "$GEN" \
  -Xcc "-fmodule-map-file=$GEN/SoundskipMobileFFI.modulemap" \
  -L "$OUT" -lSoundskipMobile -L "$ROOT/target/release" -lsoundskip_mobile \
  -Xlinker -rpath -Xlinker "$OUT" -Xlinker -rpath -Xlinker "$ROOT/target/release" \
  -o "$OUT/smoke"
case "$(uname -s)" in
  Darwin) DYLD_LIBRARY_PATH="$OUT:$ROOT/target/release${DYLD_LIBRARY_PATH:+:$DYLD_LIBRARY_PATH}" "$OUT/smoke" "$ROOT/build/fixtures" ;;
  Linux) LD_LIBRARY_PATH="$OUT:$ROOT/target/release${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}" "$OUT/smoke" "$ROOT/build/fixtures" ;;
esac
