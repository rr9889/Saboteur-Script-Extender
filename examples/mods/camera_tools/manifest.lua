return {
    name = "camera_tools",
    displayName = "Photo Location Tools",
    version = "1.0.0",
    author = "SABSE",
    description = "Configurable photo-location bookmarks and camera focus inspection; no camera mutation.",
    apiVersion = 1,
    gameBuilds = { "any" },
    entry = "main.lua",
    load = "startup",
    settings = {
        { key = "bookmark_key", type = "int", default = 122, min = 0, max = 255 },
        { key = "show_hud", type = "bool", default = true },
    },
}
