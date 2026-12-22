return {
    name = "stream_state_watch",
    displayName = "Stream State Watch",
    version = "1.0.0",
    author = "SABSE",
    description = "Read-only watch list for WSD block and static entity-tag loading state.",
    apiVersion = 1,
    gameBuilds = { "any" },
    entry = "main.lua",
    load = "startup",
    settings = {
        { key = "sample_seconds", type = "float", default = 1.0, min = 1.0, max = 60.0 },
        { key = "block_keys", type = "string", default = "" },
        { key = "static_tags", type = "string", default = "" },
    },
}
