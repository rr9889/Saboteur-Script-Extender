-- Read-only streaming observation. Configure semicolon-, comma-, or newline-separated names.
local engine = SABSE.engine
local interval = tonumber(SABSE.config.sample_seconds) or 1
if interval < 1 or interval > 60 then interval = 1 end

local MAX_NAMES_PER_KIND = 8
local function parse_names(value, label)
  local names, seen = {}, {}
  if type(value) ~= 'string' then return names end
  for raw in value:gmatch('[^,;\r\n]+') do
    local name = raw:match('^%s*(.-)%s*$')
    local key = name:lower()
    if #name > 0 and not seen[key] then
      if #names >= MAX_NAMES_PER_KIND then
        SABSE.log(label .. ' watch list is limited to ' .. MAX_NAMES_PER_KIND .. ' entries')
        break
      end
      names[#names + 1] = name
      seen[key] = true
    end
  end
  return names
end

local blocks = parse_names(SABSE.config.block_keys or SABSE.config.block_paths, 'Block')
local tags = parse_names(SABSE.config.static_tags, 'Static tag')
local last_state, last_error = {}, {}

local function location_suffix()
  local player = engine.player()
  if not player then return '' end
  local p = engine.position(player)
  local interior = engine.interior()
  local where = ''
  if p then where = string.format(' player=(%.2f,%.2f,%.2f)', p.x, p.y, p.z) end
  if interior ~= nil then where = where .. ' interior=' .. tostring(interior) end
  return where
end

local function sample(kind, name, query)
  local key = kind .. ':' .. name
  local loaded, err = query(name)
  if loaded == nil then
    local message = tostring(err or 'query failed')
    if last_error[key] ~= message then
      SABSE.log(kind .. ' query unavailable for ' .. name .. ': ' .. message)
      last_error[key] = message
    end
    return
  end
  last_error[key] = nil
  local previous = last_state[key]
  if previous == nil then
    SABSE.log(kind .. ' initial state ' .. name .. ' loaded=' .. tostring(loaded) .. location_suffix())
  elseif previous ~= loaded then
    SABSE.log(kind .. ' state changed ' .. name .. ' loaded=' .. tostring(loaded) .. location_suffix())
  end
  last_state[key] = loaded
end

local function status_line()
  local out = {}
  local function append(kind, names)
    for _, name in ipairs(names) do
      local key = kind .. ':' .. name
      local value = last_state[key]
      local label = value == nil and (last_error[key] and 'error' or 'pending') or tostring(value)
      out[#out + 1] = kind .. ':' .. name .. '=' .. label
    end
  end
  append('WSD', blocks)
  append('TAG', tags)
  if #out == 0 then return 'No block keys or static tags configured' end
  return table.concat(out, '; ')
end

SABSE.command('streamwatch.status', function()
  local line = status_line()
  SABSE.log(line)
  return line
end)

if #blocks + #tags == 0 then
  SABSE.log('No watch names configured; set block_keys and/or static_tags')
else
  SABSE.log('Watching ' .. #blocks .. ' block keys and ' .. #tags .. ' static tags at ' .. interval .. ' second intervals (read only)')
  SABSE.every(interval, function()
    for _, name in ipairs(blocks) do sample('BLOCK', name, engine.block_loaded) end
    for _, name in ipairs(tags) do sample('TAG', name, engine.custom_tag_loaded) end
  end)
end

return {}
