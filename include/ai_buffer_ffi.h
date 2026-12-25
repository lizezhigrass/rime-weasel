#pragma once

#include <stdbool.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef struct AiBufferHandle AiBufferHandle;
typedef void (*AiSpanCallback)(const char* text_utf8, int style, void* userdata);
typedef void (*AiWakeupCallback)(void* userdata);

/* Dynamic loader function pointer table for ai_buffer_ffi.dll so WeaselServer.exe
 * runs seamlessly even if ai_buffer_ffi.dll is temporarily absent. */
typedef AiBufferHandle* (*PFN_ai_buf_create)(const char* lua_dir_utf8);
typedef void (*PFN_ai_buf_destroy)(AiBufferHandle* h);
typedef void (*PFN_ai_buf_set_wakeup_callback)(AiBufferHandle* h,
                                               AiWakeupCallback cb,
                                               void* userdata);
typedef bool (*PFN_ai_buf_drain_wakeup)(AiBufferHandle* h);
typedef void (*PFN_ai_buf_reload_config)(AiBufferHandle* h);
typedef bool (*PFN_ai_buf_is_process_excluded)(AiBufferHandle* h,
                                               const char* proc_name_utf8);
typedef void (*PFN_ai_buf_set_live_preedit)(AiBufferHandle* h,
                                            const char* preedit_utf8);
typedef void (*PFN_ai_buf_append)(AiBufferHandle* h,
                                  const char* text_utf8,
                                  bool auto_check);
typedef void (*PFN_ai_buf_op)(AiBufferHandle* h, const char* op_utf8);
typedef bool (*PFN_ai_buf_has_buf)(AiBufferHandle* h);
typedef bool (*PFN_ai_buf_has_pend)(AiBufferHandle* h);
typedef bool (*PFN_ai_buf_is_busy)(AiBufferHandle* h);
typedef bool (*PFN_ai_buf_is_visible)(AiBufferHandle* h);
typedef char* (*PFN_ai_buf_take_commit)(AiBufferHandle* h);
typedef void (*PFN_ai_buf_free_str)(char* s);
typedef void (*PFN_ai_buf_emit_panel)(AiBufferHandle* h,
                                      AiSpanCallback cb,
                                      void* userdata);

#ifdef __cplusplus
}
#endif
