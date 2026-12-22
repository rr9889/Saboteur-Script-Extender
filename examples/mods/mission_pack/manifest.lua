return {
    name = "mission_pack",
    displayName = "Survey Mission Example",
    version = "1.0.0",
    author = "SABSE",
    description = "A repeatable reach-location objective using an existing named world object.",
    apiVersion = 1,
    gameBuilds = { "any" },
    entry = "main.lua",
    load = "startup",
    settings = {
        { key = "arrival_radius", type = "float", default = 3.0, min = 0.5, max = 50.0 },
    },
}
