#include "soundskip.h"

#include <assert.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

static char *take(SsResult *result, uint32_t expected) {
    assert(result != NULL);
    size_t length = ss_result_len_v1(result);
    char *copy = malloc(length + 1);
    assert(copy != NULL);
    memcpy(copy, ss_result_data_v1(result), length);
    copy[length] = '\0';
    uint32_t status = ss_result_status_v1(result);
    ss_result_free_v1(result);
    if (status != expected) {
        fprintf(stderr, "status %u, expected %u: %s\n", status, expected, copy);
        abort();
    }
    return copy;
}

int main(void) {
    assert(ss_abi_version_v1() == SS_ABI_VERSION_V1);
    const uint8_t *kind = (const uint8_t *)"guid";
    const uint8_t *id = (const uint8_t *)"550e8400-e29b-41d4-a716-446655440000";
    char *podcast = take(ss_podcast_key_v1(kind, 4, id, 36), SS_OK_V1);
    assert(strcmp(podcast, "afb1442c28eb9c47bf841d58529be175f189b075c691b84b60325fb9e63839b4") == 0);
    char *key = take(ss_episode_key_v1((uint8_t *)podcast, strlen(podcast),
                    (const uint8_t *)"ep-1", 4), SS_OK_V1);
    assert(strcmp(key, "0d8bc7f01150e89917e8e0e4de6cc4b425cf8780e0aa27a6866a5d8eeee0ca56") == 0);
    free(podcast);

    int16_t *pcm = malloc(48000 * sizeof(*pcm));
    assert(pcm != NULL);
    uint32_t seed = 1;
    for (size_t i = 0; i < 48000; ++i) {
        seed = seed * 1664525u + 1013904223u;
        /* memcpy preserves signed sample bits without implementation-defined conversion. */
        uint16_t bits = (uint16_t)(seed >> 16);
        memcpy(&pcm[i], &bits, sizeof(bits));
    }
    char *annotation = take(ss_pcm_mark_v1(pcm, 48000, (uint8_t *)key, strlen(key),
                            2000, 4000), SS_OK_V1);
    char *resolved = take(ss_pcm_resolve_v1(pcm, 48000, (uint8_t *)key, strlen(key),
                          (uint8_t *)annotation, strlen(annotation)), SS_OK_V1);
    assert(strstr(resolved, "\"clock\":\"pcm-s16-mono-8000hz\"") != NULL);
    assert(strstr(resolved, "\"startMs\":2000") != NULL);
    assert(strstr(resolved, "\"endMs\":4000") != NULL);
    free(resolved);
    free(annotation);
    free(pcm);

    size_t mp3_length = 80 * 417;
    uint8_t *mp3 = calloc(mp3_length, 1);
    assert(mp3 != NULL);
    for (uint32_t i = 0; i < 80; ++i) {
        size_t base = i * 417;
        mp3[base] = 0xff;
        mp3[base + 1] = 0xfb;
        mp3[base + 2] = 0x90;
        mp3[base + 100] = (uint8_t)i;
    }
    annotation = take(ss_mp3_mark_frames_v1(mp3, mp3_length, (uint8_t *)key, strlen(key),
                      20, 40), SS_OK_V1);
    resolved = take(ss_mp3_resolve_v1(mp3, mp3_length, (uint8_t *)key, strlen(key),
                    (uint8_t *)annotation, strlen(annotation)), SS_OK_V1);
    assert(strstr(resolved, "\"clock\":\"mp3-encoded-frame-milliseconds\"") != NULL);
    assert(strstr(resolved, "\"startMs\":522") != NULL);
    assert(strstr(resolved, "\"endMs\":1044") != NULL);
    free(annotation);
    free(resolved);
    free(mp3);
    free(key);

    char *error = take(ss_podcast_key_v1(NULL, 1, id, 36), SS_INVALID_ARGUMENT_V1);
    assert(strlen(error) > 0);
    free(error);
    assert(ss_result_status_v1(NULL) == SS_INVALID_ARGUMENT_V1);
    assert(ss_result_len_v1(NULL) == 0);
    assert(ss_result_data_v1(NULL) == NULL);
    ss_result_free_v1(NULL);
    puts("C ABI smoke passed (identity, PCM, MP3, ownership, errors)");
    return 0;
}
