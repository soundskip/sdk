#ifndef SOUNDSKIP_NATIVE_H
#define SOUNDSKIP_NATIVE_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#define SS_ABI_VERSION_V1 1u
#define SS_OK_V1 0u
#define SS_INVALID_ARGUMENT_V1 1u
#define SS_OPERATION_FAILED_V1 2u
#define SS_PANIC_V1 3u

typedef struct SsResult SsResult;

/*
 * Experimental ABI 1; independent of annotation protocol versions.
 * Every operation returns one owned result, including on failure. Free it
 * exactly once with ss_result_free_v1 (NULL is allowed). Do not free its data.
 * Result data is UTF-8, NOT NUL-terminated; valid until the result is freed.
 * Successful identity data is hex text, mark data is protocol-v1 JSON, resolve
 * data is a local envelope with clock, evidence, and protocol resolution.
 * Failure data is a diagnostic, never usable as a successful match.
 *
 * Inputs are borrowed only during the call, never retained or modified.
 * Nonempty inputs must point to readable storage for their entire length;
 * PCM must be int16_t-aligned, mono 8000 Hz, with lengths in samples.
 * NULL is allowed only for zero-length inputs. No input may be mutated
 * concurrently. A live result may be read concurrently, but freeing requires
 * exclusive ownership. Invalid/dangling pointers or double-free are caller UB.
 * Inputs are capped at 512 MiB audio, 1 MiB annotations, 4096 bytes identity
 * text, and 64 bytes keys. Strings are exact UTF-8 with explicit byte lengths.
 * Unwinding Rust panics become SS_PANIC_V1; OOM/abort cannot be recovered.
 */
uint32_t ss_abi_version_v1(void);

SsResult *ss_podcast_key_v1(const uint8_t *kind, size_t kind_len,
                          const uint8_t *identifier, size_t identifier_len);
SsResult *ss_episode_key_v1(const uint8_t *podcast_key, size_t podcast_key_len,
                          const uint8_t *guid, size_t guid_len);

SsResult *ss_pcm_mark_v1(const int16_t *samples, size_t sample_count,
                       const uint8_t *episode_key, size_t episode_key_len,
                       uint32_t start_ms, uint32_t end_ms);
SsResult *ss_pcm_resolve_v1(const int16_t *samples, size_t sample_count,
                          const uint8_t *episode_key, size_t episode_key_len,
                          const uint8_t *annotations, size_t annotations_len);

/* Frame indices are zero-based; end_frame is exclusive. No MP3 decoding occurs. */
SsResult *ss_mp3_mark_frames_v1(const uint8_t *audio, size_t audio_len,
                              const uint8_t *episode_key, size_t episode_key_len,
                              uint32_t start_frame, uint32_t end_frame);
SsResult *ss_mp3_resolve_v1(const uint8_t *audio, size_t audio_len,
                          const uint8_t *episode_key, size_t episode_key_len,
                          const uint8_t *annotations, size_t annotations_len);

/* NULL result: invalid-argument status, NULL data, zero length. */
uint32_t ss_result_status_v1(const SsResult *result);
const uint8_t *ss_result_data_v1(const SsResult *result);
size_t ss_result_len_v1(const SsResult *result);
void ss_result_free_v1(SsResult *result);

#ifdef __cplusplus
}
#endif
#endif
