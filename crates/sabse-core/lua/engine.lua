-- Typed, read-only engine facade. Names/signatures from the Saboteur registration map and shipped Lua.
-- Returns factory(globals,options). Does not touch native memory or invent missing game bindings.
return function(globals, options)
  globals, options = globals or _G, options or {}
  local api = {}
  local function generation()
    if type(options.generation) == 'function' then return options.generation() end
    return options.generation or 1
  end
  local names = {
    named={'Util','GetHandleByName'}, position={'Object','GetPosition'}, angle={'Object','GetAngle'},
    health={'Object','GetHealth'}, alive={'Object','IsAlive'}, disguise={'Actor','IsDisguised'},
    vehicle={'Actor','GetVehicle'}, escalation={'Suspicion','GetEscalation'},
    camera_focus={'FocusPt','GetForceCameraFocus'}, interior={'Util','GetPlayersInterior'},
    block_loaded={'Util','IsBlockLoaded'}, custom_tag_loaded={'Util','IsCustomTagLoaded'}
  }
  local function binding(name)
    local path=names[name]
    local namespace=path and globals[path[1]]
    local fn=type(namespace)=='table' and namespace[path[2]] or nil
    if type(fn)=='function' then return fn end
    return nil
  end
  local function call(name,...)
    local fn=binding(name)
    if not fn then return false,'unavailable binding: ' .. table.concat(names[name],'.') end
    return pcall(fn,...)
  end
  local function finite(n) return type(n)=='number' and n==n and n~=math.huge and n~=-math.huge end
  local function boolean(v)
    if v==true or v==1 then return true end
    if v==false or v==0 then return false end
    return nil,'binding did not return boolean or 0/1'
  end
  local function string_flag(name,value,label)
    if type(value)~='string' or #value==0 or #value>4095 or value:find('%z') then
      return nil,'invalid ' .. label
    end
    local ok,result=call(name,value)
    if not ok then return nil,tostring(result) end
    return boolean(result)
  end
  local function wrap(handle, name)
    if type(handle)~='userdata' then return nil,'object unavailable' end
    return {handle=handle,generation=generation(),name=name}
  end
  local function handle(ref)
    if type(ref)~='table' or type(ref.handle)~='userdata' then return nil,'expected object reference' end
    if ref.generation~=generation() then return nil,'stale object generation' end
    return ref.handle
  end
  function api.capability(name)
    if name=='player' then return binding('named')~=nil end
    return names[name]~=nil and binding(name)~=nil
  end
  function api.capabilities()
    local out={}; for name in pairs(names) do out[name]=api.capability(name) end
    out.player=api.capability('player'); return out
  end
  function api.named(name)
    if type(name)~='string' or #name==0 or #name>256 or name:find('%z') then return nil,'invalid object name' end
    local ok,raw=call('named',name)
    if not ok then return nil,tostring(raw) end
    return wrap(raw,name)
  end
  function api.player() return api.named('Saboteur') end
  function api.position(ref)
    local h,why=handle(ref); if not h then return nil,why end
    local ok,x,y,z=call('position',h)
    if not ok then return nil,tostring(x) end
    if not finite(x) or not finite(y) or not finite(z) then return nil,'invalid position result' end
    return {x=x,y=y,z=z}
  end
  local function number(name,ref)
    local h,why=handle(ref); if not h then return nil,why end
    local ok,value=call(name,h)
    if not ok then return nil,tostring(value) end
    if not finite(value) then return nil,'invalid numeric result: ' .. name end
    return value
  end
  function api.angle(ref) return number('angle',ref) end
  function api.health(ref) return number('health',ref) end
  local function flag(name,ref)
    local h,why=handle(ref); if not h then return nil,why end
    local ok,value=call(name,h)
    if not ok then return nil,tostring(value) end
    return boolean(value)
  end
  function api.alive(ref) return flag('alive',ref) end
  function api.disguised(ref) return flag('disguise',ref) end
  function api.vehicle(ref)
    local h,why=handle(ref); if not h then return nil,why end
    local ok,raw=call('vehicle',h)
    if not ok then return nil,tostring(raw) end
    return wrap(raw)
  end
  function api.escalation()
    local ok,value=call('escalation')
    if not ok then return nil,tostring(value) end
    if not finite(value) then return nil,'invalid escalation result' end
    return value
  end
  function api.camera_focus()
    local ok,value=call('camera_focus')
    if not ok then return nil,tostring(value) end
    return boolean(value)
  end
  function api.interior()
    local ok,value=call('interior')
    if not ok then return nil,tostring(value) end
    if value~=nil and type(value)~='string' and type(value)~='number' then return nil,'invalid interior result' end
    return value
  end
  function api.block_loaded(key) return string_flag('block_loaded',key,'block key') end
  function api.custom_tag_loaded(tag) return string_flag('custom_tag_loaded',tag,'custom tag') end
  function api.inspect(ref)
    local h,why=handle(ref); if not h then return nil,why end
    local state={generation=ref.generation,name=ref.name,errors={}}
    for key,fn in pairs({position=api.position,angle=api.angle,health=api.health,alive=api.alive,disguised=api.disguised}) do
      local value,err=fn(ref)
      state[key]=value
      if err then state.errors[key]=err end
    end
    return state
  end
  function api.player_snapshot()
    local player,why=api.player(); if not player then return nil,why end
    return api.inspect(player)
  end
  function api.distance(a,b)
    if type(a)~='table' or type(b)~='table' then return nil,'expected positions' end
    for _,key in ipairs({'x','y','z'}) do if not finite(a[key]) or not finite(b[key]) then return nil,'invalid position' end end
    local dx,dy,dz=a.x-b.x,a.y-b.y,a.z-b.z
    return math.sqrt(dx*dx+dy*dy+dz*dz)
  end
  return api
end
