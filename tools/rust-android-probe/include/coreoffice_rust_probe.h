#ifndef COREOFFICE_RUST_PROBE_H
#define COREOFFICE_RUST_PROBE_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

enum coreoffice_rust_probe_status {
    COREOFFICE_RUST_PROBE_OK = 0,
    COREOFFICE_RUST_PROBE_NULL_POINTER = 1,
    COREOFFICE_RUST_PROBE_INVALID_UTF8 = 2,
    COREOFFICE_RUST_PROBE_INVALID_LENGTH = 3,
    COREOFFICE_RUST_PROBE_PANIC = 255
};

uint32_t coreoffice_rust_probe_abi_version(void);

/*
 * Checks UTF-8 without taking ownership of the input buffer.
 *
 * Safety contract: when len > 0, data must reference at least len readable
 * bytes for the duration of the call. data may be NULL only when len == 0.
 * The function never retains data.
 */
int32_t coreoffice_rust_probe_validate_utf8(const uint8_t *data, size_t len);

#ifdef __cplusplus
}
#endif

#endif /* COREOFFICE_RUST_PROBE_H */
