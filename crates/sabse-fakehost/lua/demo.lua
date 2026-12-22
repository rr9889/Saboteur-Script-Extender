-- SABSE offline fake host demo (M0.6) — runs with NO game process.
--
--   cargo run --release -p sabse-fakehost -- run crates/sabse-fakehost/lua/demo.lua
--
-- The VM is the vendored stock Lua 5.1.0 compiled with the game's numeric ABI
-- (lua_Number = float); `_G` carries the frozen catalogue's 26 namespace tables /
-- 898 binding names as marker functions.

local function call(table_name, binding)
    local namespace = _G[table_name]
    assert(type(namespace) == "table", table_name .. " namespace missing")
    local fn = namespace[binding]
    assert(type(fn) == "function", table_name .. "." .. binding .. " is not a function")
    return fn()
end

print("lua: " .. _VERSION)
print("tables: Actor=" .. type(_G.Actor) .. ", Util=" .. type(_G.Util))
print("binding marker: " .. call("Actor", "AddFaceExpression"))

-- Float ABI: 2^24 + 1 is not representable in the game's lua_Number.
print("float precision: 16777217 == 16777216 -> " .. tostring(16777217 == 16777216))

-- The C-side traceback errfunc and the Lua-side xpcall recipe both catch errors.
local ok, err = pcall(function() error("demo error") end)
print("pcall catches: " .. tostring(ok) .. " " .. tostring(tostring(err):match("demo error") ~= nil))

return "demo ok"
