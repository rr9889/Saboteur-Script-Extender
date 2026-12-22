return {
    name = "stealth_observer",
    displayName = "Stealth Observer",
    version = "1.0.0",
    author = "SABSE",
    description = "Persistent disguise and escalation observations using read-only engine queries.",
    apiVersion = 1,
    gameBuilds = { "any" },
    entry = "main.lua",
    load = "startup",
    settings = {
        { key = "sample_seconds", type = "float", default = 1.0, min = 0.1, max = 60.0 },
        { key = "show_hud", type = "bool", default = false },
    },
}
