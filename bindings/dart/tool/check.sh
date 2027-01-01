#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
: "${SOUNDSKIP_NATIVE_LIBRARY:?Set the absolute path to the native shared library}"
dart pub get --enforce-lockfile
dart format --output=none --set-exit-if-changed lib example test
dart analyze --fatal-infos
dart run test/smoke.dart "$SOUNDSKIP_NATIVE_LIBRARY"
dart run example/synthetic.dart "$SOUNDSKIP_NATIVE_LIBRARY"
