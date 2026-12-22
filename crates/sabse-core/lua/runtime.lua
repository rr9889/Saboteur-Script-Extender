-- SABSE shared runtime. Lua 5.1 / lua_Number=float. Returns a factory; performs no IO on its own.
-- Local mods are trusted code. Environments prevent accidental collisions, not hostile access.
local unpack, select, pcall, xpcall = unpack, select, pcall, xpcall
local function pack(...) return { n = select('#', ...), ... } end
local function finite(n) return type(n) == 'number' and n == n and n ~= math.huge and n ~= -math.huge end
local function identifier(s)
  return type(s) == 'string' and #s > 0 and #s <= 128 and s:match('^[%w_%-%.]+$') ~= nil
end

local json = { null = {} }
local array_mt = {}
function json.array(values) return setmetatable(values or {}, array_mt) end
function json.encode(value)
  local seen = {}
  local function quote(s)
    return '"' .. s:gsub('[%z\1-\31\\"]', function(c)
      local escapes = { ['"']='\\"', ['\\']='\\\\', ['\n']='\\n', ['\r']='\\r', ['\t']='\\t' }
      return escapes[c] or string.format('\\u%04x', c:byte())
    end) .. '"'
  end
  local function encode(v, depth)
    if depth > 64 then error('JSON depth exceeds 64', 0) end
    if v == json.null or v == nil then return 'null' end
    if type(v) == 'boolean' then return tostring(v) end
    if type(v) == 'number' then
      if not finite(v) then error('JSON requires finite numbers', 0) end
      return string.format('%.9g', v)
    end
    if type(v) == 'string' then return quote(v) end
    if type(v) ~= 'table' then error('JSON cannot encode ' .. type(v), 0) end
    if seen[v] then error('JSON cycle', 0) end
    seen[v] = true
    local count, maximum, array = 0, 0, true
    for k in pairs(v) do
      count = count + 1
      if type(k) ~= 'number' or k < 1 or k % 1 ~= 0 then array = false
      elseif k > maximum then maximum = k end
    end
    array = array and (count > 0 or getmetatable(v) == array_mt) and count == maximum
    local out = {}
    if array then
      for i = 1, maximum do out[i] = encode(v[i], depth + 1) end
    else
      local keys = {}
      for k in pairs(v) do
        if type(k) ~= 'string' then error('JSON object keys must be strings', 0) end
        keys[#keys + 1] = k
      end
      table.sort(keys)
      for i, k in ipairs(keys) do out[i] = quote(k) .. ':' .. encode(v[k], depth + 1) end
    end
    seen[v] = nil
    return (array and '[' or '{') .. table.concat(out, ',') .. (array and ']' or '}')
  end
  local out = encode(value, 0)
  if #out > 1048576 then error('JSON exceeds 1 MiB', 0) end
  return out
end

function json.decode(text)
  assert(type(text) == 'string' and #text <= 1048576, 'JSON input must be <= 1 MiB')
  local pos = 1
  local function fail(message) error('JSON byte ' .. pos .. ': ' .. message, 0) end
  local function ws() local _, e = text:find('^[ \t\r\n]*', pos); pos = (e or pos - 1) + 1 end
  local function utf8(n)
    if n < 128 then return string.char(n) end
    if n < 2048 then return string.char(192 + math.floor(n / 64), 128 + n % 64) end
    if n < 65536 then return string.char(224 + math.floor(n / 4096), 128 + math.floor(n / 64) % 64, 128 + n % 64) end
    return string.char(240 + math.floor(n / 262144), 128 + math.floor(n / 4096) % 64, 128 + math.floor(n / 64) % 64, 128 + n % 64)
  end
  local function hex()
    local s = text:sub(pos, pos + 3)
    if #s ~= 4 or not s:match('^%x%x%x%x$') then fail('invalid unicode escape') end
    pos = pos + 4
    return tonumber(s, 16)
  end
  local function str()
    pos = pos + 1
    local out = {}
    while pos <= #text do
      local c = text:sub(pos, pos); pos = pos + 1
      if c == '"' then return table.concat(out) end
      if c == '\\' then
        local e = text:sub(pos, pos); pos = pos + 1
        local escapes = { ['"']='"', ['\\']='\\', ['/']='/', b='\b', f='\f', n='\n', r='\r', t='\t' }
        if escapes[e] then out[#out + 1] = escapes[e]
        elseif e == 'u' then
          local n = hex()
          if n >= 55296 and n <= 56319 then
            if text:sub(pos, pos + 1) ~= '\\u' then fail('missing low surrogate') end
            pos = pos + 2
            local low = hex()
            if low < 56320 or low > 57343 then fail('invalid low surrogate') end
            n = 65536 + (n - 55296) * 1024 + low - 56320
          elseif n >= 56320 and n <= 57343 then fail('unexpected low surrogate') end
          out[#out + 1] = utf8(n)
        else fail('invalid escape') end
      else
        if c:byte() < 32 then fail('unescaped control character') end
        out[#out + 1] = c
      end
    end
    fail('unterminated string')
  end
  local value
  value = function(depth)
    if depth > 64 then fail('depth exceeds 64') end
    ws()
    local c = text:sub(pos, pos)
    if c == '"' then return str() end
    if c == '[' or c == '{' then
      local object, out, used = c == '{', {}, {}
      if not object then setmetatable(out, array_mt) end
      local closing = object and '}' or ']'
      pos = pos + 1; ws()
      if text:sub(pos, pos) == closing then pos = pos + 1; return out end
      while true do
        local key = #out + 1
        if object then
          ws(); if text:sub(pos, pos) ~= '"' then fail('expected object key') end
          key = str(); ws()
          if used[key] then fail('duplicate key') end
          used[key] = true
          if text:sub(pos, pos) ~= ':' then fail('expected colon') end
          pos = pos + 1
        end
        out[key] = value(depth + 1); ws()
        local nextc = text:sub(pos, pos); pos = pos + 1
        if nextc == closing then return out end
        if nextc ~= ',' then fail('expected comma or close') end
      end
    end
    for word, decoded in pairs({ ['true']=true, ['false']=false, ['null']=json.null }) do
      if text:sub(pos, pos + #word - 1) == word then pos = pos + #word; return decoded end
    end
    local start = pos
    if c == '-' then pos = pos + 1 end
    c = text:sub(pos, pos)
    if c == '0' then pos = pos + 1
    elseif c:match('[1-9]') then repeat pos = pos + 1 until not text:sub(pos, pos):match('%d')
    else fail('expected value') end
    if text:sub(pos, pos) == '.' then
      pos = pos + 1
      if not text:sub(pos, pos):match('%d') then fail('expected fraction') end
      repeat pos = pos + 1 until not text:sub(pos, pos):match('%d')
    end
    c = text:sub(pos, pos)
    if c == 'e' or c == 'E' then
      pos = pos + 1; c = text:sub(pos, pos)
      if c == '+' or c == '-' then pos = pos + 1 end
      if not text:sub(pos, pos):match('%d') then fail('expected exponent') end
      repeat pos = pos + 1 until not text:sub(pos, pos):match('%d')
    end
    local n = tonumber(text:sub(start, pos - 1))
    if not finite(n) then fail('nonfinite number') end
    return n
  end
  local out = value(0); ws()
  if pos <= #text then fail('trailing input') end
  return out
end

return function(host, options)
  host, options = host or {}, options or {}
  local runtime = { version = '1.0.0-dev', api_version = 1, generation = options.generation or 1, json = json }
  local mods, events, timers, commands, hooks = {}, {}, {}, {}, {}
  local now, sequence, depth = 0, 0, 0
  local budget = options.error_budget or 3
  local window = options.error_window or 60
  local instructions = options.instruction_budget or 200000
  local callback_limit = options.callback_limit or 1000
  local profile_enabled = false
  local profile_clock = host.clock or (os and os.clock)
  local function clock_now()
    if type(profile_clock) ~= 'function' then return nil end
    local ok, value = pcall(profile_clock)
    if ok and finite(value) then return value end
  end
  local function record_profile(m, started)
    if not started then return end
    local finished = clock_now()
    if not finished or finished < started then return end
    local elapsed, stats = finished - started, m.performance
    stats.calls = stats.calls + 1
    stats.total_seconds = stats.total_seconds + elapsed
    stats.last_seconds = elapsed
    stats.max_seconds = math.max(stats.max_seconds, elapsed)
  end
  local function log(id, level, message)
    if host.log then pcall(host.log, id, level, tostring(message)) end
  end
  local function token() sequence = sequence + 1; return sequence end
  local function active(m) return m and m.enabled end
  local function owned(m)
    assert(active(m), 'mod disabled: ' .. m.id)
    assert(m.resources < 1024, 'mod registration limit exceeded')
    m.resources = m.resources + 1
  end
  local function sorted(t)
    local keys = {}; for k in pairs(t) do keys[#keys + 1] = k end
    table.sort(keys); return keys
  end
  local function traceback(err)
    if debug and debug.traceback then return debug.traceback(tostring(err), 2) end
    return tostring(err)
  end
  local function guarded(m, origin, fn, ...)
    if not active(m) then return false, 'mod disabled' end
    local args, result = pack(...), nil
    local started = profile_enabled and clock_now() or nil
    local oldhook, oldmask, oldcount
    local hook_enabled = instructions > 0 and debug and debug.sethook and debug.gethook
    if hook_enabled then
      oldhook, oldmask, oldcount = debug.gethook()
      local remaining = instructions
      debug.sethook(function()
        remaining = remaining - 1000
        if remaining <= 0 then debug.sethook(); error('SABSE instruction budget exceeded', 0) end
      end, '', 1000)
    end
    local ok, err = xpcall(function() result = pack(fn(unpack(args, 1, args.n))) end, traceback)
    if hook_enabled then
      if oldhook then debug.sethook(oldhook, oldmask, oldcount) else debug.sethook() end
    end
    record_profile(m, started)
    if ok then return true, unpack(result, 1, result.n) end
    log(m.id, 'error', origin .. ': ' .. tostring(err))
    local recent = {}
    for _, at in ipairs(m.errors) do if now - at <= window then recent[#recent + 1] = at end end
    recent[#recent + 1] = now; m.errors = recent; m.last_error = tostring(err)
    if #recent >= budget then runtime.disable(m.id, 'error budget exceeded') end
    return false, err
  end
  function runtime.disable(id, reason)
    local m = mods[id]
    if not m then return false, 'unknown mod' end
    if not m.enabled then return true end
    m.enabled = false
    for key, list in pairs(events) do
      for i = #list, 1, -1 do if list[i].owner == m then table.remove(list, i) end end
      if #list == 0 then events[key] = nil end
    end
    for key, item in pairs(timers) do if item.owner == m then timers[key] = nil end end
    for key, item in pairs(commands) do if item.owner == m then commands[key] = nil end end
    for target, bykey in pairs(hooks) do
      for key, item in pairs(bykey) do
        for i = #item.chain, 1, -1 do
          if item.chain[i].owner == m then table.remove(item.chain, i) end
        end
        if #item.chain == 0 then
          if target[key] == item.wrapper then target[key] = item.original
          else log(id, 'warning', 'hook changed externally; leaving current value: ' .. tostring(key)) end
          bykey[key] = nil
        end
      end
      if next(bykey) == nil then hooks[target] = nil end
    end
    if host.cleanup then pcall(host.cleanup, id) end
    log(id, 'info', 'disabled: ' .. (reason or 'requested'))
    return true
  end
  function runtime.emit(name, ...)
    assert(identifier(name), 'invalid event name')
    if depth >= 16 then return false, 'event recursion limit' end
    local list, copy = events[name] or {}, {}
    for i, item in ipairs(list) do copy[i] = item end
    depth = depth + 1
    for _, item in ipairs(copy) do if active(item.owner) then guarded(item.owner, 'event:' .. name, item.fn, ...) end end
    depth = depth - 1
    return true
  end
  function runtime.tick(dt)
    assert(finite(dt) and dt >= 0, 'dt must be finite and nonnegative')
    now = now + dt
    runtime.emit('tick', dt)
    local count = 0
    for _, id in ipairs(sorted(timers)) do
      local item = timers[id]
      if item and active(item.owner) and item.due <= now then
        count = count + 1
        if count > callback_limit then log('core', 'warning', 'timer callback limit; deferred'); break end
        if item.interval then item.due = now + item.interval
        else timers[id] = nil; item.owner.resources = item.owner.resources - 1 end
        guarded(item.owner, 'timer:' .. id, item.fn, dt)
      end
    end
  end
  function runtime.command(name, ...)
    local item = commands[name]
    if not item or not active(item.owner) then return false, 'unknown command: ' .. tostring(name) end
    return guarded(item.owner, 'command:' .. name, item.fn, ...)
  end
  local capabilities = { lua_mods=true, events=true, timers=true, commands=true, hooks=true, json=true,
    persistence=type(host.storage_read)=='function' and type(host.storage_write)=='function',
    hud=type(host.hud)=='function', input=type(host.key_down)=='function',
    instruction_budget=debug and type(debug.sethook)=='function' or false }
  for k, v in pairs(host.capabilities or {}) do capabilities[k] = v == true end
  local function api_for(m)
    local api = { version=runtime.version, api_version=runtime.api_version, mod_id=m.id, state=m.state, json=json,
      engine=host.engine or {}, native=host.native or {}, config=m.config, generation=runtime.generation }
    function api.capability(name) return capabilities[name] == true end
    function api.log(message, level) log(m.id, level or 'info', message) end
    function api.on(name, fn)
      assert(identifier(name) and type(fn)=='function', 'event requires name and function'); owned(m)
      local item = { id=token(), owner=m, fn=fn }
      events[name] = events[name] or {}; events[name][#events[name] + 1] = item
      return item.id
    end
    function api.off(id)
      for _, list in pairs(events) do
        for i, item in ipairs(list) do
          if item.id == id and item.owner == m then table.remove(list, i); m.resources=m.resources-1; return true end
        end
      end
      return false
    end
    function api.emit(name, ...) assert(active(m), 'mod disabled'); return runtime.emit(name, ...) end
    local function timer(seconds, fn, repeating)
      assert(finite(seconds) and seconds >= 0 and (not repeating or seconds > 0) and type(fn)=='function', 'invalid timer')
      owned(m); local id = token()
      timers[id] = { owner=m, fn=fn, due=now + seconds, interval=repeating and seconds or nil }
      return id
    end
    function api.after(seconds, fn) return timer(seconds, fn, false) end
    function api.every(seconds, fn) return timer(seconds, fn, true) end
    function api.cancel(id)
      if timers[id] and timers[id].owner == m then timers[id]=nil; m.resources=m.resources-1; return true end
      return false
    end
    function api.command(name, fn)
      assert(identifier(name) and type(fn)=='function', 'invalid command')
      assert(not commands[name], 'command already owned: ' .. name); owned(m)
      commands[name] = { owner=m, fn=fn }; return name
    end
    function api.hook(target, key, fn)
      assert(type(target)=='table' and type(target[key])=='function' and type(fn)=='function', 'hook requires table function')
      owned(m); hooks[target] = hooks[target] or {}
      local item = hooks[target][key]
      if not item then
        item = { original=target[key], chain={} }; hooks[target][key]=item
        item.wrapper = function(...)
          local chain = {}; for i, entry in ipairs(item.chain) do chain[i]=entry end
          local function invoke(index, ...)
            local entry = chain[index]
            if not entry then return item.original(...) end
            if not active(entry.owner) then return invoke(index + 1, ...) end
            local called, next_result = false, nil
            local function nextfn(...)
              if not called then
                called=true
                next_result=pack(pcall(invoke, index + 1, ...))
              end
              if not next_result[1] then error(next_result[2], 0) end
              return unpack(next_result, 2, next_result.n)
            end
            local args=pack(...)
            local result=pack(guarded(entry.owner, 'hook:' .. tostring(key), entry.fn, nextfn, unpack(args,1,args.n)))
            if result[1] then return unpack(result,2,result.n) end
            return nextfn(unpack(args,1,args.n))
          end
          return invoke(1, ...)
        end
        target[key] = item.wrapper
      else assert(target[key] == item.wrapper, 'hook target changed externally') end
      local id=token(); item.chain[#item.chain + 1] = { id=id, owner=m, fn=fn }; return id
    end
    function api.hud(text, seconds)
      assert(active(m), 'mod disabled')
      if not host.hud then return false, 'hud unavailable' end
      return host.hud(m.id, tostring(text), seconds or 3)
    end
    function api.key_down(key)
      if not active(m) or not host.key_down then return false end
      return host.key_down(key) == true
    end
    function api.migrate(fn) assert(type(fn)=='function','migration requires function'); m.migrate=fn end
    return api
  end
  function runtime.load(manifest, source, initial_state)
    assert(type(manifest)=='table' and identifier(manifest.id) and type(source)=='string','load requires validated manifest and source')
    local id=manifest.id
    if mods[id] and mods[id].enabled then return false,'mod already loaded: ' .. id end
    local m={id=id, enabled=true, state={}, config=manifest.config or {}, errors={}, resources=0,
      performance={calls=0,total_seconds=0,last_seconds=0,max_seconds=0},
      state_version=manifest.state_version or 1, source=source, manifest=manifest}
    for k,v in pairs(initial_state or {}) do m.state[k]=v end
    mods[id]=m; m.api=api_for(m)
    m.env=setmetatable({ SABSE=m.api },{__index=_G}); m.env._G=m.env
    local fn,err=loadstring(source,'@SABSE/mods/' .. id .. '/' .. (manifest.entry or 'main.lua'))
    if not fn then log(id,'error',err); runtime.disable(id,'syntax error'); return false,err end
    setfenv(fn,m.env)
    local ok,result=guarded(m,'load',fn)
    if not ok then runtime.disable(id,'load failed'); return false,result end
    log(id,'info','loaded'); return true,m.api
  end
  function runtime.reload(id, source)
    local m=mods[id]; if not m then return false,'unknown mod' end
    local manifest, oldstate=m.manifest,m.state
    runtime.disable(id,'reload')
    return runtime.load(manifest,source or m.source,oldstate)
  end
  local function saveid(id) assert(type(id)=='string' and #id>0 and #id<=256, 'save identity must be a string') end
  function runtime.save(id)
    saveid(id)
    if not capabilities.persistence then return false,'persistence unavailable' end
    local failures={}
    for _,name in ipairs(sorted(mods)) do
      local m=mods[name]
      if active(m) then
        local ok,err=guarded(m,'save',function()
          local data=json.encode({ version=m.state_version, state=m.state })
          local wrote,why=host.storage_write(id,name,data)
          if wrote ~= true then error(why or 'storage write refused') end
        end)
        if not ok then failures[#failures+1]=name .. ': ' .. tostring(err) end
      end
    end
    return #failures==0,table.concat(failures,'\n')
  end
  function runtime.restore(id)
    saveid(id)
    if not capabilities.persistence then return false,'persistence unavailable' end
    local failures={}
    for _,name in ipairs(sorted(mods)) do
      local m=mods[name]
      if active(m) then
        local ok,err=guarded(m,'restore',function()
          local text,why=host.storage_read(id,name)
          if text==nil then if why then error(why) end; return end
          local data=json.decode(text)
          assert(type(data)=='table' and type(data.state)=='table' and finite(data.version), 'invalid persistence envelope')
          local state=data.state
          if data.version ~= m.state_version then
            assert(m.migrate,'state version mismatch requires migration')
            state=m.migrate(data.version,state,m.state_version)
            assert(type(state)=='table','migration must return state table')
          end
          for k in pairs(m.state) do m.state[k]=nil end
          for k,v in pairs(state) do m.state[k]=v end
        end)
        if not ok then failures[#failures+1]=name .. ': ' .. tostring(err) end
      end
    end
    return #failures==0,table.concat(failures,'\n')
  end
  function runtime.snapshot()
    local out={version=runtime.version,generation=runtime.generation,time=now,mods={}}
    for _,id in ipairs(sorted(mods)) do
      local m=mods[id]
      out.mods[#out.mods+1]={id=id,enabled=m.enabled,errors=#m.errors,last_error=m.last_error}
    end
    return out
  end
  function runtime.profile(enabled)
    if enabled ~= nil then
      assert(type(enabled) == 'boolean', 'profile expects a boolean')
      if enabled and not profile_enabled then
        for _, m in pairs(mods) do
          m.performance = {calls=0,total_seconds=0,last_seconds=0,max_seconds=0}
        end
      end
      profile_enabled = enabled
    end
    return profile_enabled, type(profile_clock) == 'function'
  end
  function runtime.diagnostics()
    local out = {
      version=runtime.version, api_version=runtime.api_version, generation=runtime.generation,
      time=now, profiling=profile_enabled, mods={}, events={}, timers={}, commands={}, hooks={}
    }
    local active_resources={}
    local function count_resource(id) active_resources[id]=(active_resources[id] or 0)+1 end
    for _, id in ipairs(sorted(mods)) do
      local m, perf = mods[id], mods[id].performance
      out.mods[#out.mods + 1] = {
        id=id, enabled=m.enabled, errors=#m.errors, last_error=m.last_error,
        registered_resources=m.resources, active_resources=0,
        performance={calls=perf.calls,total_seconds=perf.total_seconds,
          last_seconds=perf.last_seconds,max_seconds=perf.max_seconds}
      }
    end
    for _, name in ipairs(sorted(events)) do
      local owners = {}
      for _, item in ipairs(events[name]) do
        owners[#owners + 1] = item.owner.id
        count_resource(item.owner.id)
      end
      table.sort(owners)
      out.events[#out.events + 1] = {name=name,count=#owners,owners=owners}
    end
    for _, id in ipairs(sorted(timers)) do
      local item = timers[id]
      out.timers[#out.timers + 1] = {id=id,owner=item.owner.id,due=item.due,interval=item.interval}
      count_resource(item.owner.id)
    end
    for _, name in ipairs(sorted(commands)) do
      out.commands[#out.commands + 1] = {name=name,owner=commands[name].owner.id}
      count_resource(commands[name].owner.id)
    end
    for target, bykey in pairs(hooks) do
      for key, item in pairs(bykey) do
        local owners = {}
        for _, entry in ipairs(item.chain) do owners[#owners + 1] = entry.owner.id end
        table.sort(owners)
        out.hooks[#out.hooks + 1] = {target=tostring(target),key=tostring(key),count=#owners,owners=owners}
        for _, entry in ipairs(item.chain) do count_resource(entry.owner.id) end
      end
    end
    table.sort(out.hooks,function(a,b)
      if a.target == b.target then return a.key < b.key end
      return a.target < b.target
    end)
    for _, item in ipairs(out.mods) do item.active_resources=active_resources[item.id] or 0 end
    return out
  end
  function runtime.shutdown()
    for _,id in ipairs(sorted(mods)) do runtime.disable(id,'runtime shutdown') end
  end
  return runtime
end
