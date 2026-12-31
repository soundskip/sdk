"""Read local duration clocks for label validation, without decoding MP3 payloads."""

import wave

BITRATES = (0, 32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320)
RATES = (44100, 48000, 32000)


def inspect(path, audio_format):
    if audio_format == "wav":
        with wave.open(str(path), "rb") as audio:
            if (audio.getnchannels(), audio.getsampwidth(), audio.getframerate()) != (1, 2, 8000):
                raise ValueError("benchmark WAV must be mono signed 16-bit 8 kHz PCM")
            count = audio.getnframes()
            if count:
                audio.setpos(count - 1)
                if len(audio.readframes(1)) != 2:
                    raise ValueError("truncated benchmark WAV")
        return {"durationMs": count * 1000 // 8000, "sampleCount": count}
    with path.open("rb") as source:
        source.seek(0, 2)
        size = source.tell()
        source.seek(0)
        header = source.read(10)
        start = 0
        if header.startswith(b"ID3"):
            if len(header) != 10 or header[3] not in (3, 4) or any(x >= 128 for x in header[6:]):
                raise ValueError("unsupported ID3 metadata")
            tag_size = 0
            for byte in header[6:]:
                tag_size = tag_size * 128 + byte
            start = 10 + tag_size + (10 if header[3] == 4 and header[5] & 16 else 0)
            if start > 16 * 1024 * 1024:
                raise ValueError("ID3 metadata exceeds benchmark limit")
        end = size
        if size >= 128:
            source.seek(size - 128)
            if source.read(3) == b"TAG":
                end -= 128
        offset, count, rate = start, 0, None
        while offset < end:
            source.seek(offset)
            raw = source.read(4)
            if len(raw) != 4:
                raise ValueError("truncated MP3 header")
            header = int.from_bytes(raw, "big")
            bitrate_index, rate_index = (header >> 12) & 15, (header >> 10) & 3
            if (header >> 21 != 2047 or (header >> 19) & 3 != 3 or
                    (header >> 17) & 3 != 1 or not 1 <= bitrate_index <= 14 or rate_index == 3):
                raise ValueError("expected complete MPEG-1 Layer III frames")
            sample_rate = RATES[rate_index]
            if rate is not None and rate != sample_rate:
                raise ValueError("mixed MP3 sample rates")
            rate = sample_rate
            length = 144000 * BITRATES[bitrate_index] // rate + ((header >> 9) & 1)
            if offset + length > end:
                raise ValueError("truncated MP3 frame")
            offset += length
            count += 1
        if not count or offset != end:
            raise ValueError("no complete MP3 frame clock")
    return {"durationMs": count * 1152 * 1000 // rate, "frameCount": count, "sampleRate": rate}
