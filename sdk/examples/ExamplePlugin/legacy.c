#include "../../compat/sabse_1_0.h"
SABSE_EXPORT const SABSE_PluginInfo_1_0 SABSEPlugin_Info = {
    0x53414250u, sizeof(SABSE_PluginInfo_1_0), 1, 0x00010000u,
    "LegacyPlugin", "1.0.0", "SABSE"
};
SABSE_EXPORT int32_t SABSE_CALL SABSEPlugin_Load(const SABSE_Host_1_0 *host) {
    if (!host || host->abi_version != 1 || host->api_version < 0x00010000u ||
        host->struct_size < sizeof(SABSE_Host_1_0)) return 0;
    return host->log(host->context, 0, "API1.0 prefix plugin loaded on newer host") == 0;
}
