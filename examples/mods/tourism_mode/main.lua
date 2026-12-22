-- Paris sightseeing stops. Sky-drop uses the live-verified Object.Teleport +
-- Object.SetInvincible route; it never calls PlayerTeleportToPos or save/load APIs.
local state = SABSE.state
local api = SABSE

local stops = {
  { id = 'eiffel', name = 'Eiffel Tower', x = -1141.0, z = 345.0 },
  { id = 'notre_dame', name = 'Notre-Dame', x = -330.0, z = 430.0 },
  { id = 'arc', name = 'Arc de Triomphe', x = -850.0, z = 570.0 },
  { id = 'sacre_coeur', name = 'Sacré-Cœur', x = -650.0, z = 950.0 },
}

local safe_return = { name = 'Belle de Nuit', x = -75.9946, z = -748.5533 }
local drop_height = tonumber(api.config.drop_height) or 210
if drop_height < 120 or drop_height > 250 then drop_height = 210 end
local show_hud = api.config.show_hud ~= false
local test_warning = 'AUTOMATED TEST: DO NOT TOUCH THE GAME OR PRESS ANYTHING. GAME WILL CLOSE.'
local test_complete = 'AUTOMATED TEST COMPLETE: DO NOT TOUCH THE GAME OR PRESS ANYTHING. GAME WILL CLOSE.'

state.selected = tonumber(state.selected) or 1
state.selected = math.max(1, math.min(#stops, math.floor(state.selected)))
state.visits = type(state.visits) == 'table' and state.visits or {}

local active_drop
local hidden = false
state.test_lock = state.test_lock == true

local function hud(text, seconds)
  if state.test_lock then
    pcall(api.hud, test_warning, 0)
  elseif show_hud and not hidden then
    pcall(api.hud, text, seconds or 6)
  end
end

local function stop_at(index)
  state.selected = (index - 1) % #stops + 1
  local stop = stops[state.selected]
  hud(string.format('PARIS TOUR  |  %d/%d  |  %s  |  tourism.next / tourism.drop', state.selected, #stops, stop.name), 8)
  return true, state.selected, stop.name
end

local function selected_stop()
  return stops[state.selected]
end

local function handle()
  if type(Util) ~= 'table' or type(Util.GetHandleByName) ~= 'function' then
    return nil, 'player lookup unavailable'
  end
  local ok, value = pcall(Util.GetHandleByName, 'Saboteur')
  if not ok or value == nil or value == 0 then return nil, 'player is not available' end
  return value
end

local function native_call(namespace, name, ...)
  if type(namespace) ~= 'table' or type(namespace[name]) ~= 'function' then
    return false, name .. ' unavailable'
  end
  local result = { pcall(namespace[name], ...) }
  if not result[1] then return false, tostring(result[2]) end
  return true, unpack(result, 2)
end

local function set_invincible(enabled)
  local player, why = handle()
  if not player then return false, why end
  local ok, result = native_call(Object, 'SetInvincible', player, enabled)
  if not ok then return false, result end
  return true
end

local function position(player)
  local ok, x, y, z = native_call(Object, 'GetPosition', player)
  if not ok then return nil, x end
  if type(x) ~= 'number' or type(y) ~= 'number' or type(z) ~= 'number'
      or x ~= x or y ~= y or z ~= z or math.abs(x) == math.huge
      or math.abs(y) == math.huge or math.abs(z) == math.huge then
    return nil, 'invalid player position'
  end
  return { x = x, y = y, z = z }
end

local function safe_return_drop(reason)
  local previous = active_drop
  local attempts = previous and previous.recovery_attempts or 0
  if attempts >= 2 then
    if previous and not previous.trouble_reported then
      previous.trouble_reported = true
      hud('TOUR RECOVERY UNSTABLE  |  Fall protection remains on', 10)
      api.log('recovery retry limit reached; fall protection remains on', 'error')
    end
    return false
  end
  local player, why = handle()
  if not player then
    active_drop = nil
    set_invincible(false)
    hud('TOUR DROP STOPPED  |  ' .. tostring(why or reason), 8)
    return false
  end
  local ok, err = native_call(Object, 'Teleport', player, safe_return.x, 190, safe_return.z, 0)
  if not ok then
    active_drop = nil
    set_invincible(false)
    hud('TOUR RECOVERY FAILED  |  ' .. tostring(err), 8)
    api.log('safe return failed: ' .. tostring(err), 'error')
    return false
  end
  active_drop = { stop = safe_return, launch_y = 190, polls = 0, stable = 0,
    last_y = nil, recovery = true, reason = reason, recovery_attempts = attempts + 1 }
  hud('TOUR RECOVERY  |  Returning to Belle de Nuit', 8)
  api.log('emergency recovery sky-drop started: ' .. tostring(reason), 'warning')
  return true
end

local function finish_drop(position_now)
  local drop = active_drop
  active_drop = nil
  local off, off_error = set_invincible(false)
  if drop.recovery then
    hud(off and 'TOUR RECOVERY COMPLETE  |  Belle de Nuit' or
      ('TOUR LANDED  |  Invincibility clear failed: ' .. tostring(off_error)), 10)
    return
  end
  state.visits[drop.stop.id] = (tonumber(state.visits[drop.stop.id]) or 0) + 1
  api.emit('tourism.landed', drop.stop.id, position_now.x, position_now.y, position_now.z)
  if off then
    hud('TOUR STOP  |  ' .. drop.stop.name .. '  |  LANDED  |  tourism.next', 10)
    api.log(string.format('landed at %s (%.1f, %.1f, %.1f)', drop.stop.name,
      position_now.x, position_now.y, position_now.z))
  else
    hud('TOUR LANDED  |  Invincibility clear failed', 10)
    api.log('invincibility clear failed after ' .. drop.stop.name .. ': ' .. tostring(off_error), 'error')
  end
end

local function begin_drop(stop, recovery)
  if active_drop then return false, 'a sky-drop is already in progress' end
  if type(Object) ~= 'table' or type(Object.Teleport) ~= 'function'
      or type(Object.SetInvincible) ~= 'function' or type(Object.GetPosition) ~= 'function' then
    return false, 'required sky-drop bindings are unavailable'
  end
  local player, why = handle()
  if not player then return false, why end

  if type(Actor) == 'table' and type(Actor.GetVehicle) == 'function' then
    local ok, vehicle = pcall(Actor.GetVehicle, player)
    if ok and vehicle ~= nil and vehicle ~= 0 and vehicle ~= false then
      return false, 'exit the vehicle before starting a sky-drop'
    end
  end

  local current, position_error = position(player)
  if not current then return false, position_error end

  local inv, inv_error = set_invincible(true)
  if not inv then return false, 'could not enable fall protection: ' .. tostring(inv_error) end
  local launch_y = recovery and 190 or math.max(250, (tonumber(stop.y) or 40) + drop_height)
  local teleported, teleport_error = native_call(Object, 'Teleport', player, stop.x, launch_y, stop.z, 0)
  if not teleported then
    set_invincible(false)
    return false, 'sky-drop teleport failed: ' .. tostring(teleport_error)
  end

  active_drop = { stop = stop, launch_y = launch_y, polls = 0, stable = 0,
    last_y = current.y, recovery = recovery == true }
  local title = recovery and 'Belle de Nuit' or stop.name
  hud('SKY DROP  |  ' .. title .. '  |  Falling under fall protection', 8)
  api.log(string.format('sky-drop started: %s from y=%.1f', title, launch_y))
  return true, title, launch_y
end

api.command('tourism.test_warning', function()
  state.test_lock = true
  hidden = false
  local called, accepted, detail = pcall(api.hud, test_warning, 0)
  if not called then return false, tostring(accepted) end
  if accepted == false or accepted == 0 or accepted == nil then
    return false, tostring(detail or 'HUD warning was not accepted')
  end
  return true, test_warning
end)

api.command('tourism.test_complete', function()
  state.test_lock = false
  hidden = false
  local called, accepted, detail = pcall(api.hud, test_complete, 0)
  if not called then return false, tostring(accepted) end
  if accepted == false or accepted == 0 or accepted == nil then
    return false, tostring(detail or 'completion notice was not accepted')
  end
  if type(SABSEHost) == 'table' and type(SABSEHost.Hud) == 'function' then
    pcall(SABSEHost.Hud, 'sabse.test_gate', test_complete, 0)
  end
  return true, test_complete
end)

api.command('tourism.status', function()
  local stop = selected_stop()
  local phase = active_drop and (active_drop.recovery and 'recovering' or 'falling') or 'ready'
  local visits = 0
  for _, count in pairs(state.visits) do visits = visits + (tonumber(count) or 0) end
  return true, state.selected, #stops, stop.name, phase, visits
end)

api.command('tourism.next', function() return stop_at(state.selected + 1) end)
api.command('tourism.previous', function() return stop_at(state.selected - 1) end)
api.command('tourism.select', function(value)
  local wanted = tonumber(value)
  if wanted then
    if wanted % 1 ~= 0 or wanted < 1 or wanted > #stops then return false, 'select a stop from 1 to 4' end
    return stop_at(wanted)
  end
  if type(value) == 'string' then
    local needle = value:lower():gsub('%s+', '')
    for index, stop in ipairs(stops) do
      if stop.id == needle or stop.name:lower():gsub('%s+', '') == needle then return stop_at(index) end
    end
  end
  return false, 'unknown stop; use eiffel, notre_dame, arc, or sacre_coeur'
end)
api.command('tourism.drop', function()
  local ok, why = begin_drop(selected_stop(), false)
  if not ok then hud('SKY DROP REFUSED  |  ' .. tostring(why), 8) end
  return ok, why or selected_stop().name
end)
api.command('tourism.return', function()
  local ok, why = begin_drop(safe_return, true)
  if not ok then hud('TOUR RETURN REFUSED  |  ' .. tostring(why), 8) end
  return ok, why or safe_return.name
end)
api.command('tourism.show', function()
  hidden = false
  local stop = selected_stop()
  hud(string.format('PARIS TOUR  |  %d/%d  |  %s  |  tourism.next / tourism.drop', state.selected, #stops, stop.name), 8)
  return true, stop.name
end)
api.command('tourism.hide', function()
  hidden = true
  api.hud('TOURISM PANEL HIDDEN  |  run tourism.show in command.lua', 4)
  return true
end)

api.every(0.5, function()
  local drop = active_drop
  if not drop then return end
  drop.polls = drop.polls + 1
  local player, why = handle()
  if not player then
    active_drop = nil
    set_invincible(false)
    hud('SKY DROP STOPPED  |  ' .. tostring(why), 8)
    return
  end
  local now, position_error = position(player)
  if not now then
    if drop.polls >= 80 then safe_return_drop(position_error) end
    return
  end
  local _, alive = native_call(Object, 'IsAlive', player)
  if alive == false or alive == 0 then
    active_drop = nil
    set_invincible(false)
    hud('SKY DROP STOPPED  |  Sean is down', 8)
    return
  end
  if now.y < -30 then
    if drop.recovery then
      safe_return_drop('recovery fell below the world')
    else
      safe_return_drop('fell below the world')
    end
    return
  end

  if drop.last_y ~= nil and math.abs(now.y - drop.last_y) < 0.7 and now.y < drop.launch_y - 5 then
    drop.stable = drop.stable + 1
  else
    drop.stable = 0
  end
  drop.last_y = now.y
  if drop.stable >= 4 then
    finish_drop(now)
    return
  end
  if drop.polls % 8 == 0 then
    hud('SKY DROP  |  ' .. drop.stop.name .. string.format('  |  altitude %.0f m', now.y), 3)
  end
  if drop.polls >= 80 then
    if drop.recovery then
      if not drop.timeout_reported then
        drop.timeout_reported = true
        hud('TOUR RECOVERY STILL RUNNING  |  Fall protection remains on', 10)
        api.log('safe-return landing check timed out; fall protection remains on', 'error')
      end
      drop.polls = 0
    else
      safe_return_drop('landing check timed out')
    end
  end
end)

hud(string.format('PARIS TOUR  |  1/%d  |  EIFFEL TOWER  |  tourism.next / tourism.drop', #stops), 8)
api.log('Paris Tourism Mode ready; use tourism.next/previous/select/drop/return from command.lua')
