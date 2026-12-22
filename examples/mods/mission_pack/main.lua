-- A small mission state machine using existing objects. No objects spawned or game save modified.
local engine,state=SABSE.engine,SABSE.state
state.completed=state.completed or 0
local radius=tonumber(SABSE.config.arrival_radius) or 3
if radius<0.5 or radius>50 then radius=3 end
SABSE.command('survey.start',function(target_name)
  local target,why=engine.named(target_name)
  if not target then return false,why end
  local position,err=engine.position(target)
  if not position then return false,err end
  -- Store names/coordinates, never session handles, in persistent mod state.
  state.target_name=target_name
  state.target_position=position
  state.active=true
  SABSE.hud('Survey objective: reach '..target_name,5)
  SABSE.emit('survey.started',target_name)
  return true
end)
SABSE.command('survey.status',function()
  return state.active==true,state.target_name or '',state.completed
end)
SABSE.command('survey.cancel',function()
  state.active=false
  return true
end)
SABSE.every(0.25,function()
  if state.active~=true then return end
  local player=engine.player()
  if not player then return end
  local position=engine.position(player)
  if not position then return end
  local distance=engine.distance(position,state.target_position)
  if distance and distance<=radius then
    state.active=false
    state.completed=state.completed+1
    SABSE.hud('Survey complete: '..state.target_name,5)
    SABSE.log('Completed survey '..state.target_name..'; total '..state.completed)
    SABSE.emit('survey.completed',state.target_name,state.completed)
  end
end)
