#include "sabse.h"

SABSE_EXPORT const SABSE_PluginInfo SABSEPlugin_Info = {
    SABSE_PLUGIN_MAGIC, sizeof(SABSE_PluginInfo), SABSE_ABI_VERSION,
    SABSE_API_VERSION, "ExamplePlugin", "1.0.0", "SABSE"
};
static const SABSE_Host *api;

static int32_t SABSE_CALL example_add(uintptr_t user, const SABSE_CallContext *context,
    const SABSE_Value *args, uint32_t argc, SABSE_Value *results,
    uint32_t capacity, uint32_t *written) {
    (void)user;
    if (!context || !context->generation || argc != 2 || capacity < 1 ||
        args[0].kind != SABSE_NUMBER || args[1].kind != SABSE_NUMBER)
        return SABSE_E_INVALID;
    results[0].kind = SABSE_NUMBER;
    results[0].number = args[0].number + args[1].number;
    results[0].string = 0;
    results[0].string_bytes = 0;
    *written = 1;
    return SABSE_OK;
}
static int32_t SABSE_CALL example_echo(uintptr_t user, const SABSE_CallContext *context,
    const SABSE_Value *args, uint32_t argc, SABSE_Value *results,
    uint32_t capacity, uint32_t *written) {
    (void)user; (void)context;
    if (argc != 1 || capacity < 1) return SABSE_E_INVALID;
    results[0] = args[0];
    *written = 1;
    return SABSE_OK;
}

SABSE_EXPORT int32_t SABSE_CALL SABSEPlugin_Load(const SABSE_Host *host) {
    if (!host || host->abi_version != SABSE_ABI_VERSION ||
        host->api_version < SABSE_API_VERSION ||
        !SABSE_FIELD_AVAILABLE(host, register_function)) return 0;
    api = host;
    {
        const SABSE_Function add = { sizeof(SABSE_Function), "example.add", 2, 2, example_add, 0 };
        const SABSE_Function echo = { sizeof(SABSE_Function), "example.echo", 1, 1, example_echo, 0 };
        if (api->register_function(api->context, &add) != SABSE_OK ||
            api->register_function(api->context, &echo) != SABSE_OK) return 0;
    }
    api->log(api->context, 0, "ExamplePlugin loaded");
    return 1;
}
SABSE_EXPORT void SABSE_CALL SABSEPlugin_Event(const SABSE_Event *event) {
    if (!api || !event || event->struct_size < sizeof(SABSE_Event)) return;
    if (event->type == SABSE_EVENT_VM_READY) {
        api->log(api->context, 0, "ExamplePlugin VM ready");
        if (api->capability(api->context, "action.example.ping") == 1)
            api->queue_action(api->context, event->generation, 1,
                "example.ping", "hello from native SDK");
    }
    if (event->type == SABSE_EVENT_ACTION_RESULT && event->result == SABSE_OK)
        api->log(api->context, 0, "ExamplePlugin action completed");
}
SABSE_EXPORT void SABSE_CALL SABSEPlugin_Tick(uint32_t generation, float dt) {
    (void)generation; (void)dt;
}
