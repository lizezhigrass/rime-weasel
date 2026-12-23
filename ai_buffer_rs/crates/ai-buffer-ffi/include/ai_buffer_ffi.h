#ifndef AI_BUFFER_FFI_H
#define AI_BUFFER_FFI_H

#include <stdbool.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef struct AiBufferHandle AiBufferHandle;

// Span styles emitted by ai_buf_emit_panel:
// Header tokens:
//   10 = BadgeAccent, 11 = BadgeGreen, 12 = CountMuted,
//   13 = AiMuted, 14 = AiYellow, 15 = AiGreen, 16 = AiRed, 17 = ModelHint, 18 = Newline
// Buffer inline text tokens:
//   0 = Normal, 1 = CurArrow ("▸"), 2 = DelCur, 3 = AddCur,
//   4 = DelPend, 5 = AddPend, 6 = Accepted, 7 = Preedit
typedef void (*AiSpanCallback)(const char *text_utf8, int style, void *userdata);

AiBufferHandle *ai_buf_create(const char *lua_dir_utf8);
void ai_buf_destroy(AiBufferHandle *h);

// Non-blocking Linux eventfd (-1 on non-Linux). Poll readable in fcitx5 EventLoop.
int ai_buf_wakeup_fd(AiBufferHandle *h);

// Drain wakeup_fd, apply completed AI results & debounce timer, hot-reload config if changed.
// Returns true if UI should be refreshed.
bool ai_buf_drain_wakeup(AiBufferHandle *h);

void ai_buf_reload_config(AiBufferHandle *h);
void ai_buf_append(AiBufferHandle *h, const char *text_utf8, bool auto_check);
void ai_buf_op(AiBufferHandle *h, const char *op_utf8);

bool ai_buf_has_buf(AiBufferHandle *h);
bool ai_buf_has_pend(AiBufferHandle *h);
bool ai_buf_is_busy(AiBufferHandle *h);
bool ai_buf_is_visible(AiBufferHandle *h);

// Returns UTF-8 string to commit via ic->commitString(), or NULL. Free with ai_buf_free_str().
char *ai_buf_take_commit(AiBufferHandle *h);
void ai_buf_free_str(char *s);

// Emits header + buffer inline-diff spans via callback (zero C++ JSON parsing).
void ai_buf_emit_panel(AiBufferHandle *h, AiSpanCallback cb, void *userdata);

// Synchronously tests current model config (used by settings tool / diagnostics). Free with ai_buf_free_str().
char *ai_buf_test_model(AiBufferHandle *h, const char *task_utf8);

#ifdef __cplusplus
}
#endif

#endif // AI_BUFFER_FFI_H
