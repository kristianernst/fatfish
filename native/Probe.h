#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
uint64_t ff_session_event(uint32_t code);
uint64_t ff_epoch(void);
bool ff_check_pixels(const uint8_t *data, size_t len, size_t width, size_t height,
                     uint32_t source, uint64_t epoch);
int32_t ff_storage_probe(const char *library, const char *directory,
                         const uint8_t *key, bool create);
