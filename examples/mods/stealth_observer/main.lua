-- Observation example: no suspicion/disguise state is modified.
local engine=SABSE.engine
local state=SABSE.state
state.disguise_entries=state.disguise_entries or 0
state.escalation_changes=state.escalation_changes or 0
local previous_disguise,previous_escalation
local interval=tonumber(SABSE.config.sample_seconds) or 1
if interval<0.1 or interval>60 then interval=1 end
SABSE.every(interval,function()
  local player=engine.player()
  if not player then return end
  local disguise=engine.disguised(player)
  if disguise~=nil then
    if previous_disguise==false and disguise then
      state.disguise_entries=state.disguise_entries+1
      SABSE.emit('stealth.disguise_entered',state.disguise_entries)
      if SABSE.config.show_hud then SABSE.hud('Disguises observed: '..state.disguise_entries,3) end
    end
    previous_disguise=disguise
  end
  local escalation=engine.escalation()
  if escalation~=nil then
    if previous_escalation~=nil and previous_escalation~=escalation then
      state.escalation_changes=state.escalation_changes+1
      SABSE.log('Escalation changed: '..previous_escalation..' -> '..escalation)
    end
    previous_escalation=escalation
  end
end)
SABSE.command('stealth.stats',function()
  return state.disguise_entries,state.escalation_changes
end)
SABSE.log('Stealth observation active; counters persist through SABSE storage')
