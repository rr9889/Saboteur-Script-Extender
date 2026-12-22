#ifndef SABSE_H
#define SABSE_H

/* SABSE native SDK, ABI 1, API 1.1. Windows x86; default alignment; cdecl.
 * Native plugins are trusted machine code. No Lua state or engine pointers cross
 * this ABI. Never throw C++ exceptions or unwind Rust through its callbacks.
 * The host table and its opaque context remain valid for the process lifetime.
 */
#include <stddef.h>
#include <stdint.h>
#if defined(_WIN32)
# define SABSE_CALL __cdecl
# define SABSE_EXPORT __declspec(dllexport)
#else
# define SABSE_CALL
# define SABSE_EXPORT
#endif
#ifdef __cplusplus
extern "C" {
#endif

#define SABSE_ABI_VERSION 1u
#define SABSE_API_VERSION 0x00010001u
#define SABSE_PLUGIN_MAGIC 0x53414250u
#define SABSE_FIELD_AVAILABLE(host, field) ((host)->struct_size >= offsetof(SABSE_Host, field) + sizeof((host)->field))

enum SABSE_Result {
    SABSE_OK = 0, SABSE_E_INVALID = -1, SABSE_E_UNAVAILABLE = -2,
    SABSE_E_STALE = -3, SABSE_E_FULL = -4, SABSE_E_DISABLED = -5,
    SABSE_E_THREAD = -6, SABSE_E_INTERNAL = -7, SABSE_E_CONFLICT = -8
};
enum SABSE_EventType {
    SABSE_EVENT_VM_READY = 1, SABSE_EVENT_DISABLED = 2,
    SABSE_EVENT_ACTION_RESULT = 3, SABSE_EVENT_SHUTDOWN = 4
};

/* Export as DATA named SABSEPlugin_Info. All strings are inline, UTF-8,
 * NUL-terminated. No pointers or relocations may appear in this record; it is
 * inspected from disk before LoadLibrary runs any plugin entry point.
 * New ABI-compatible metadata fields may only be appended.
 */
typedef struct SABSE_PluginInfo {
    uint32_t magic;
    uint32_t struct_size;
    uint32_t abi_version;
    uint32_t required_api;
    char name[64];             /* unique ASCII identifier [A-Za-z0-9_.-] */
    char version[32];
    char author[64];
} SABSE_PluginInfo;

typedef struct SABSE_Event {
    uint32_t struct_size;
    uint32_t type;
    uint32_t generation;
    int32_t result;
    uint32_t request_id;
} SABSE_Event;

enum SABSE_ValueKind { SABSE_NIL = 0, SABSE_BOOL = 1, SABSE_NUMBER = 2, SABSE_STRING = 3 };
typedef struct SABSE_Value {
    uint32_t kind;
    float number;         /* bool uses exactly 0.0f or 1.0f */
    const char *string;   /* UTF-8 view; not necessarily NUL-terminated */
    uint32_t string_bytes;
} SABSE_Value;
typedef struct SABSE_CallContext {
    uint32_t struct_size;
    uint32_t generation;
} SABSE_CallContext;
/* Args/results <=16 each; strings <=4095 bytes each. Result views must point to
 * memory that stays valid until the host copies it immediately after return;
 * never return a pointer to a local stack variable. The callback runs on the
 * game thread; no yielding, exceptions, or direct calls into engine state.
 */
typedef int32_t (SABSE_CALL *SABSE_FunctionFn)(uintptr_t user,
    const SABSE_CallContext *context, const SABSE_Value *args, uint32_t argc,
    SABSE_Value *results, uint32_t capacity, uint32_t *written);
typedef struct SABSE_Function {
    uint32_t struct_size;
    const char *name;
    uint32_t min_args;
    uint32_t max_args;
    SABSE_FunctionFn callback;
    uintptr_t user;
} SABSE_Function;

typedef struct SABSE_Host {
    uint32_t struct_size;
    uint32_t abi_version;
    uint32_t api_version;
    uintptr_t context; /* opaque; pass back unchanged; never dereference */
    /* All three services may be called from any thread, are bounded, and return
     * promptly. log level: 0=info, 1=warning, 2=error. capability: 1/0 or error. */
    int32_t (SABSE_CALL *log)(uintptr_t context, uint32_t level, const char *text);
    int32_t (SABSE_CALL *capability)(uintptr_t context, const char *name);
    /* Copy and queue a named action (ASCII <=127 bytes), UTF-8 payload <=4095.
     * generation must match the latest VM_READY event; IDs are nonzero and are
     * unique among this plugin's outstanding requests. Queueing never executes
     * Lua or touches the engine. Action results arrive on the game thread.
     * query capability("action.<name>") before using an action.
     */
    int32_t (SABSE_CALL *queue_action)(uintptr_t context, uint32_t generation,
        uint32_t request_id, const char *action, const char *payload);
    /* API 1.1, appended. Call ONLY during Plugin_Load, on its calling thread.
     * Name is owned by this plugin; duplicate names are refused. The host copies
     * descriptor/name. Callback/user must remain valid for process lifetime.
     * Capacity: 64 functions/plugin, 256 globally. Use FIELD_AVAILABLE first.
     */
    int32_t (SABSE_CALL *register_function)(uintptr_t context,
        const SABSE_Function *function);
} SABSE_Host;

/* Load runs on the caller's loader worker; return 1 to enable, 0 to decline.
 * Event and Tick run serially on the thread that first publishes VM_READY.
 * Disabled removes pending work. Shutdown is an explicit orderly-host action,
 * not guaranteed at ExitProcess. DLLs are never hot-unloaded, even if declined.
 */
SABSE_EXPORT int32_t SABSE_CALL SABSEPlugin_Load(const SABSE_Host *host);
SABSE_EXPORT void SABSE_CALL SABSEPlugin_Event(const SABSE_Event *event);
SABSE_EXPORT void SABSE_CALL SABSEPlugin_Tick(uint32_t generation, float dt);

#ifdef __cplusplus
}
#endif
#endif
