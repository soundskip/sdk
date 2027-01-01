#!/usr/bin/env bash
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
: "${JNA_JAR:?Set JNA_JAR to the JNA 5.17.0 jar}"
JNA_JAR="$(cd "$(dirname "$JNA_JAR")" && pwd)/$(basename "$JNA_JAR")"
"$ROOT/scripts/generate.sh" kotlin
python3 "$ROOT/scripts/fixtures.py" "$ROOT/build/fixtures"
kotlinc "$ROOT/build/generated/kotlin/org/soundskip/mobile/soundskip_mobile.kt" \
  "$ROOT/examples/kotlin/Smoke.kt" "$ROOT/examples/kotlin/Utf16.kt" -classpath "$JNA_JAR" -include-runtime -d "$ROOT/build/smoke.jar"
java -Djna.library.path="$ROOT/target/release" \
  -classpath "$ROOT/build/smoke.jar:$JNA_JAR" SmokeKt "$ROOT/build/fixtures"
