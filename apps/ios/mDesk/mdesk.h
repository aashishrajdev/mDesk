// The mDesk core, written in Rust (crates/phone/src/ios.rs). See Core.swift.
#include <stdbool.h>

/// Null when it runs, else why it doesn't.
char *mdesk_start(const char *dir, const char *name, const char *downloads, bool ipad, void (*on_event)(const char *));
void mdesk_stop(void);
/// Waits for the answer: {"ok": …} or {"error": "…"}.
char *mdesk_call(const char *command, const char *args);
/// For what the functions above return.
void mdesk_free(char *text);
