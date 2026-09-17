#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
uint64_t ff_session_event(uint32_t code);
uint64_t ff_epoch(void);
bool ff_check_pixels(const uint8_t *data, size_t len, size_t width, size_t height,
                     uint32_t source, uint64_t epoch);
int32_t ff_storage_probe(const char *library, const char *directory,
                         const uint8_t *key, bool create);
int32_t ff_sqlcipher_inspect(const char *library);
int32_t ff_journal_probe(const char *library, const char *directory,
                        const uint8_t *key, bool create);
int32_t ff_journal_hold_open(const char *library, const char *directory,
                             const uint8_t *key);
int32_t ff_journal_hold_sample(void);
int32_t ff_journal_hold_close(void);
int32_t ff_owner_open(const char *library, const char *directory,
                      const uint8_t *key, bool create);
int32_t ff_owner_cmd(const char *command, const char *arg);
int32_t ff_owner_view(uint8_t *buf, size_t cap);
int32_t ff_owner_ax_open(const char *library, const char *directory,
                         const uint8_t *key, bool create, int32_t pid,
                         uint64_t start_ns, const char *token, uint64_t seconds);
int32_t ff_owner_ax_check(int32_t pid, uint64_t start_ns, const char *token);
int32_t ff_owner_ax_discover(int32_t pid);
int32_t ff_owner_ax_tick(uint64_t epoch, bool (*native_allowed)(void));
int32_t ff_owner_ax_select_begin(int32_t pid, uint64_t start_ns, uint64_t seconds, uint64_t epoch);
int32_t ff_owner_ax_select_poll(uint64_t epoch);
void ff_owner_ax_select_cancel(void);
int32_t ff_owner_ax_new_open(const char *library, const char *directory,
                             const uint8_t *key, bool create, uint64_t epoch);
