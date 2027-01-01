import 'dart:typed_data';

import 'package:soundskip_native/soundskip_native.dart';

void check(bool condition, String message) {
  if (!condition) throw StateError(message);
}

void expectNativeFailure(void Function() call) {
  try {
    call();
  } on SoundskipException {
    return;
  }
  throw StateError('Expected a native failure');
}

void main(List<String> args) {
  if (args.length != 1) throw ArgumentError('Pass the native library path');
  final sdk = SoundskipNative.open(args.single);
  final podcast = sdk.podcastKey(
    kind: 'guid',
    identifier: '550e8400-e29b-41d4-a716-446655440000',
  );
  check(
    podcast ==
        'afb1442c28eb9c47bf841d58529be175f189b075c691b84b60325fb9e63839b4',
    'podcast vector',
  );
  final key = sdk.episodeKey(podcastKey: podcast, guid: 'ep-1');
  check(
    key == '0d8bc7f01150e89917e8e0e4de6cc4b425cf8780e0aa27a6866a5d8eeee0ca56',
    'episode vector',
  );
  check(
    sdk.podcastKey(kind: 'guid', identifier: 'é') ==
        '0e2e85c931b11fa29e53aea19d98ff4fd11e3d2cd00598e7b8f2da5d3f875dcc',
    'UTF-8 byte lengths',
  );
  var surrogateFailed = false;
  try {
    sdk.podcastKey(kind: 'guid', identifier: String.fromCharCode(0xd800));
  } on ArgumentError {
    surrogateFailed = true;
  }
  check(
    surrogateFailed,
    'malformed UTF-16 must not silently alias replacement text',
  );
  var seed = 1;
  final pcm = Int16List.fromList(
    List.generate(48000, (_) {
      seed = (seed * 1664525 + 1013904223) & 0xffffffff;
      return (seed >> 16) - 32768;
    }),
  );
  final annotations = sdk.markPcm(
    pcm,
    episodeKey: key,
    startMs: 2000,
    endMs: 4000,
  );
  final shifted = Int16List(pcm.length + 800)..setAll(800, pcm);
  final resolved = sdk.resolvePcm(
    shifted,
    episodeKey: key,
    annotations: annotations,
  );
  check(resolved.clock == 'pcm-s16-mono-8000hz', 'PCM clock');
  check(resolved.evidence == 'exact-whole-listener-unique-anchors', 'evidence');
  check(resolved.intervals.single.startMs == 2100, 'shifted start');
  check(resolved.intervals.single.endMs == 4100, 'shifted end');
  final duplicate =
      Int16List(pcm.length + 8000)
        ..setAll(0, pcm)
        ..setAll(pcm.length, pcm.sublist(8000, 16000));
  expectNativeFailure(
    () => sdk.resolvePcm(duplicate, episodeKey: key, annotations: annotations),
  );
  expectNativeFailure(
    () => sdk.resolvePcm(pcm, episodeKey: key, annotations: '{"version":1}'),
  );
  expectNativeFailure(() => sdk.episodeKey(podcastKey: podcast, guid: ''));

  final mp3 = Uint8List(80 * 417);
  for (var i = 0; i < 80; i++) {
    final base = i * 417;
    mp3[base] = 0xff;
    mp3[base + 1] = 0xfb;
    mp3[base + 2] = 0x90;
    mp3[base + 100] = i;
  }
  final mp3Annotations = sdk.markMp3Frames(
    mp3,
    episodeKey: key,
    startFrame: 20,
    endFrame: 40,
  );
  final mp3Resolved = sdk.resolveMp3(
    mp3,
    episodeKey: key,
    annotations: mp3Annotations,
  );
  check(mp3Resolved.clock == 'mp3-encoded-frame-milliseconds', 'MP3 clock');
  check(mp3Resolved.intervals.single.startMs == 522, 'MP3 start');
  check(mp3Resolved.intervals.single.endMs == 1044, 'MP3 end');
  expectNativeFailure(
    () => sdk.markMp3Frames(
      Uint8List(1),
      episodeKey: key,
      startFrame: 20,
      endFrame: 40,
    ),
  );
  var rangeFailed = false;
  try {
    sdk.markPcm(pcm, episodeKey: key, startMs: -1, endMs: 4000);
  } on RangeError {
    rangeFailed = true;
  }
  check(rangeFailed, 'negative values must not wrap through uint32');
  for (var i = 0; i < 100; i++) {
    check(
      sdk.episodeKey(podcastKey: podcast, guid: 'ep-1') == key,
      'independent owned results',
    );
    expectNativeFailure(() => sdk.podcastKey(kind: 'guid', identifier: ''));
  }
  print('Dart FFI smoke passed (identity, PCM, MP3, fail-closed errors)');
}
