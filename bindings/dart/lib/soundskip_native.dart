import 'dart:convert';
import 'dart:ffi';
import 'dart:typed_data';

import 'package:ffi/ffi.dart';

final class _Result extends Opaque {}

typedef _VersionN = Uint32 Function();
typedef _VersionD = int Function();
typedef _IdentityN =
    Pointer<_Result> Function(Pointer<Uint8>, UintPtr, Pointer<Uint8>, UintPtr);
typedef _IdentityD =
    Pointer<_Result> Function(Pointer<Uint8>, int, Pointer<Uint8>, int);
typedef _PcmMarkN =
    Pointer<_Result> Function(
      Pointer<Int16>,
      UintPtr,
      Pointer<Uint8>,
      UintPtr,
      Uint32,
      Uint32,
    );
typedef _PcmMarkD =
    Pointer<_Result> Function(
      Pointer<Int16>,
      int,
      Pointer<Uint8>,
      int,
      int,
      int,
    );
typedef _Mp3MarkN =
    Pointer<_Result> Function(
      Pointer<Uint8>,
      UintPtr,
      Pointer<Uint8>,
      UintPtr,
      Uint32,
      Uint32,
    );
typedef _Mp3MarkD =
    Pointer<_Result> Function(
      Pointer<Uint8>,
      int,
      Pointer<Uint8>,
      int,
      int,
      int,
    );
typedef _PcmResolveN =
    Pointer<_Result> Function(
      Pointer<Int16>,
      UintPtr,
      Pointer<Uint8>,
      UintPtr,
      Pointer<Uint8>,
      UintPtr,
    );
typedef _PcmResolveD =
    Pointer<_Result> Function(
      Pointer<Int16>,
      int,
      Pointer<Uint8>,
      int,
      Pointer<Uint8>,
      int,
    );
typedef _Mp3ResolveN =
    Pointer<_Result> Function(
      Pointer<Uint8>,
      UintPtr,
      Pointer<Uint8>,
      UintPtr,
      Pointer<Uint8>,
      UintPtr,
    );
typedef _Mp3ResolveD =
    Pointer<_Result> Function(
      Pointer<Uint8>,
      int,
      Pointer<Uint8>,
      int,
      Pointer<Uint8>,
      int,
    );
typedef _StatusN = Uint32 Function(Pointer<_Result>);
typedef _StatusD = int Function(Pointer<_Result>);
typedef _DataN = Pointer<Uint8> Function(Pointer<_Result>);
typedef _DataD = Pointer<Uint8> Function(Pointer<_Result>);
typedef _LengthN = UintPtr Function(Pointer<_Result>);
typedef _LengthD = int Function(Pointer<_Result>);
typedef _FreeN = Void Function(Pointer<_Result>);
typedef _FreeD = void Function(Pointer<_Result>);

class SoundskipException implements Exception {
  final int status;
  final String message;
  const SoundskipException(this.status, this.message);

  @override
  String toString() => 'SoundskipException($status): $message';
}

class CandidateInterval {
  final String category;
  final int startMs;
  final int endMs;
  const CandidateInterval(this.category, this.startMs, this.endMs);
}

/// Exact boundary evidence does not establish what is inside an interval.
class NativeResolution {
  final String clock;
  final String evidence;
  final String episodeKey;
  final List<CandidateInterval> intervals;

  NativeResolution._(
    this.clock,
    this.evidence,
    this.episodeKey,
    this.intervals,
  );

  factory NativeResolution._fromJson(String json) {
    final envelope = jsonDecode(json) as Map<String, dynamic>;
    final resolution = envelope['resolution'] as Map<String, dynamic>;
    if (envelope['abiVersion'] != 1 || resolution['version'] != 1) {
      throw const FormatException('Unsupported native resolution version');
    }
    final intervals = (resolution['segments'] as List<dynamic>)
        .map((value) {
          final segment = value as Map<String, dynamic>;
          return CandidateInterval(
            segment['category'] as String,
            segment['startMs'] as int,
            segment['endMs'] as int,
          );
        })
        .toList(growable: false);
    return NativeResolution._(
      envelope['clock'] as String,
      envelope['evidence'] as String,
      resolution['episodeKey'] as String,
      List.unmodifiable(intervals),
    );
  }
}

/// Synchronous, offline ABI-v1 calls. Each call disposes native inputs and results
/// before returning, including when decoding or the native operation throws.
class SoundskipNative {
  static const _maxAudioBytes = 512 * 1024 * 1024;
  final DynamicLibrary _library;

  factory SoundskipNative.open(String path) =>
      SoundskipNative(DynamicLibrary.open(path));

  SoundskipNative(this._library) {
    final version =
        _library.lookupFunction<_VersionN, _VersionD>('ss_abi_version_v1')();
    if (version != 1) {
      throw StateError('Unsupported Soundskip ABI: $version');
    }
  }

  late final _IdentityD _podcast = _library
      .lookupFunction<_IdentityN, _IdentityD>('ss_podcast_key_v1');
  late final _IdentityD _episode = _library
      .lookupFunction<_IdentityN, _IdentityD>('ss_episode_key_v1');
  late final _PcmMarkD _pcmMark = _library.lookupFunction<_PcmMarkN, _PcmMarkD>(
    'ss_pcm_mark_v1',
  );
  late final _PcmResolveD _pcmResolve = _library
      .lookupFunction<_PcmResolveN, _PcmResolveD>('ss_pcm_resolve_v1');
  late final _Mp3MarkD _mp3Mark = _library.lookupFunction<_Mp3MarkN, _Mp3MarkD>(
    'ss_mp3_mark_frames_v1',
  );
  late final _Mp3ResolveD _mp3Resolve = _library
      .lookupFunction<_Mp3ResolveN, _Mp3ResolveD>('ss_mp3_resolve_v1');
  late final _StatusD _status = _library.lookupFunction<_StatusN, _StatusD>(
    'ss_result_status_v1',
  );
  late final _DataD _data = _library.lookupFunction<_DataN, _DataD>(
    'ss_result_data_v1',
  );
  late final _LengthD _length = _library.lookupFunction<_LengthN, _LengthD>(
    'ss_result_len_v1',
  );
  late final _FreeD _free = _library.lookupFunction<_FreeN, _FreeD>(
    'ss_result_free_v1',
  );

  String podcastKey({required String kind, required String identifier}) =>
      using((arena) {
        final (kindPtr, kindLen) = _text(kind, arena, 4);
        final (idPtr, idLen) = _text(identifier, arena, 4096);
        return _consume(_podcast(kindPtr, kindLen, idPtr, idLen));
      });

  String episodeKey({required String podcastKey, required String guid}) =>
      using((arena) {
        final (keyPtr, keyLen) = _text(podcastKey, arena, 64);
        final (guidPtr, guidLen) = _text(guid, arena, 4096);
        return _consume(_episode(keyPtr, keyLen, guidPtr, guidLen));
      });

  /// Samples are already signed 16-bit mono 8000 Hz; times use the PCM clock.
  String markPcm(
    Int16List samples, {
    required String episodeKey,
    required int startMs,
    required int endMs,
  }) => using((arena) {
    _uint32(startMs);
    _uint32(endMs);
    final (key, length) = _text(episodeKey, arena, 64);
    return _consume(
      _pcmMark(
        _pcm(samples, arena),
        samples.length,
        key,
        length,
        startMs,
        endMs,
      ),
    );
  });

  NativeResolution resolvePcm(
    Int16List samples, {
    required String episodeKey,
    required String annotations,
  }) => using((arena) {
    final (key, length) = _text(episodeKey, arena, 64);
    final (json, jsonLength) = _text(annotations, arena, 1024 * 1024);
    return NativeResolution._fromJson(
      _consume(
        _pcmResolve(
          _pcm(samples, arena),
          samples.length,
          key,
          length,
          json,
          jsonLength,
        ),
      ),
    );
  });

  /// Encoded MPEG-1 Layer III frame indices; endFrame is exclusive.
  String markMp3Frames(
    Uint8List bytes, {
    required String episodeKey,
    required int startFrame,
    required int endFrame,
  }) => using((arena) {
    _uint32(startFrame);
    _uint32(endFrame);
    final (key, length) = _text(episodeKey, arena, 64);
    return _consume(
      _mp3Mark(
        _bytes(bytes, arena, _maxAudioBytes),
        bytes.length,
        key,
        length,
        startFrame,
        endFrame,
      ),
    );
  });

  NativeResolution resolveMp3(
    Uint8List bytes, {
    required String episodeKey,
    required String annotations,
  }) => using((arena) {
    final (key, length) = _text(episodeKey, arena, 64);
    final (json, jsonLength) = _text(annotations, arena, 1024 * 1024);
    return NativeResolution._fromJson(
      _consume(
        _mp3Resolve(
          _bytes(bytes, arena, _maxAudioBytes),
          bytes.length,
          key,
          length,
          json,
          jsonLength,
        ),
      ),
    );
  });

  String _consume(Pointer<_Result> result) {
    if (result == nullptr) {
      throw StateError('Native library returned a null result');
    }
    try {
      final status = _status(result);
      // Copy before freeing: no view into Rust-owned memory escapes this call.
      final text = utf8.decode(_data(result).asTypedList(_length(result)));
      if (status != 0) throw SoundskipException(status, text);
      return text;
    } finally {
      _free(result);
    }
  }

  static (Pointer<Uint8>, int) _text(String value, Arena arena, int maxBytes) {
    if (value.length > maxBytes) {
      throw RangeError('Input exceeds $maxBytes bytes');
    }
    final encoded = utf8.encode(value);
    // Dart replaces unpaired surrogates; identity must preserve exact text instead.
    if (utf8.decode(encoded) != value) {
      throw ArgumentError('Text contains an unpaired UTF-16 surrogate');
    }
    return (_bytes(encoded, arena, maxBytes), encoded.length);
  }

  static Pointer<Uint8> _bytes(Uint8List bytes, Arena arena, int maxBytes) {
    if (bytes.length > maxBytes) {
      throw RangeError('Input exceeds $maxBytes bytes');
    }
    if (bytes.isEmpty) return nullptr;
    final pointer = arena<Uint8>(bytes.length);
    pointer.asTypedList(bytes.length).setAll(0, bytes);
    return pointer;
  }

  static Pointer<Int16> _pcm(Int16List samples, Arena arena) {
    if (samples.length > _maxAudioBytes ~/ 2) {
      throw RangeError('PCM input exceeds $_maxAudioBytes bytes');
    }
    if (samples.isEmpty) return nullptr;
    final pointer = arena<Int16>(samples.length);
    pointer.asTypedList(samples.length).setAll(0, samples);
    return pointer;
  }

  static void _uint32(int value) {
    RangeError.checkValueInInterval(value, 0, 0xffffffff);
  }
}
