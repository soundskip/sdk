import 'dart:typed_data';

import 'package:soundskip_native/soundskip_native.dart';

void main(List<String> args) {
  if (args.length != 1) {
    throw ArgumentError('Pass the path to the Soundskip native shared library');
  }
  final sdk = SoundskipNative.open(args.single);
  final podcast = sdk.podcastKey(kind: 'guid', identifier: 'synthetic-podcast');
  final episode = sdk.episodeKey(
    podcastKey: podcast,
    guid: 'synthetic-episode',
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
    episodeKey: episode,
    startMs: 2000,
    endMs: 4000,
  );
  final candidates = sdk.resolvePcm(
    pcm,
    episodeKey: episode,
    annotations: annotations,
  );
  for (final interval in candidates.intervals) {
    print(
      '${candidates.clock}: ${interval.startMs}..${interval.endMs} ms '
      '(${candidates.evidence})',
    );
  }
}
