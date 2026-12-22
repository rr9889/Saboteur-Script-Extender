-- Photo-location utility: samples position/yaw and the engine's read-only focus flag.
-- It does not claim a free camera or expose an unverified camera setter.
local engine,state=SABSE.engine,SABSE.state
state.bookmarks=state.bookmarks or {}
local key=tonumber(SABSE.config.bookmark_key) or 122 -- F11, away from F7/F9/F10 mod controls
local was_down=false
local function bookmark(label)
  local snapshot,why=engine.player_snapshot()
  if not snapshot or not snapshot.position then return false,why or 'position unavailable' end
  local row={label=tostring(label or ('Photo '..(#state.bookmarks+1))),position=snapshot.position,
    angle=snapshot.angle,forced_focus=engine.camera_focus()}
  if #state.bookmarks>=100 then table.remove(state.bookmarks,1) end
  state.bookmarks[#state.bookmarks+1]=row
  if SABSE.config.show_hud~=false then SABSE.hud('Photo location saved: '..row.label,3) end
  SABSE.log('Photo bookmark '..row.label..' @ '..row.position.x..','..row.position.y..','..row.position.z)
  return true,#state.bookmarks
end
SABSE.command('photo.bookmark',bookmark)
SABSE.command('photo.count',function() return #state.bookmarks end)
SABSE.command('photo.focus',function() return engine.camera_focus() end)
SABSE.on('tick',function()
  if not SABSE.capability('input') or key<=0 then return end
  local down=SABSE.key_down(key)
  if down and not was_down then bookmark() end
  was_down=down
end)
