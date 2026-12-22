#ifndef SABSE_COMPAT_1_0_H
#define SABSE_COMPAT_1_0_H
/* Frozen API1.0 prefix used to compile the binary backwards-compatibility gate.
 * Its host struct intentionally has no API1.1 fields or knowledge of them. */
#include <stdint.h>
#define SABSE_CALL __cdecl
#define SABSE_EXPORT __declspec(dllexport)
typedef struct SABSE_PluginInfo_1_0 {
    uint32_t magic, struct_size, abi_version, required_api;
    char name[64], version[32], author[64];
} SABSE_PluginInfo_1_0;
typedef struct SABSE_Host_1_0 {
    uint32_t struct_size, abi_version, api_version;
    uintptr_t context;
    int32_t (SABSE_CALL *log)(uintptr_t, uint32_t, const char *);
    int32_t (SABSE_CALL *capability)(uintptr_t, const char *);
    int32_t (SABSE_CALL *queue_action)(uintptr_t, uint32_t, uint32_t,
        const char *, const char *);
} SABSE_Host_1_0;
#endif
