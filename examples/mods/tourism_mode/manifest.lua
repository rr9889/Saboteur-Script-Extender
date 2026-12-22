return {
    name = "tourism_mode",
    displayName = "Paris Tourism Mode",
    version = "1.0.0",
    author = "SABSE",
    description = "Cycle through Paris landmarks and visit them with a guarded sky-drop.",
    apiVersion = 1,
    gameBuilds = { "any" },
    entry = "main.lua",
    load = "startup",
    settings = {
        { key = "drop_height", type = "int", default = 210, min = 120, max = 250 },
        { key = "show_hud", type = "bool", default = true },
    },
}
