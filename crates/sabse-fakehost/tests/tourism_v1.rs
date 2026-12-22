//! Tourism Mode uses the actual shared runtime and float Lua VM with inert game-call stubs.
use sabse_fakehost::lua::Lua;
use sabse_fakehost::vm::run_chunk;
use sabse_modmodel::manifest::{parse_manifest, ManifestContext};

const RUNTIME: &str = include_str!("../../sabse-core/lua/runtime.lua");
const TOURISM: &str = include_str!("../../../examples/mods/tourism_mode/main.lua");
const MANIFEST: &str = include_str!("../../../examples/mods/tourism_mode/manifest.lua");

fn run(source: &str) {
    let lua = Lua::new_with_stdlib().unwrap();
    let combined = format!("local factory=(function()\n{RUNTIME}\nend)()\n{source}");
    run_chunk(&lua, "@tourism_v1.lua", &combined).unwrap_or_else(|e| {
        let line = e
            .message
            .split("tourism_v1.lua:")
            .nth(1)
            .and_then(|tail| tail.split(':').next())
            .and_then(|value| value.parse::<usize>().ok())
            .unwrap_or(1);
        let source_line = combined
            .lines()
            .nth(line.saturating_sub(1))
            .unwrap_or("<out of range>");
        panic!("{e}\nsource line {line}: {source_line}");
    });
    assert_eq!(lua.top(), 0);
}

#[test]
fn tourism_manifest_is_valid_v1_mod() {
    let files = vec!["main.lua".to_string()];
    let context = ManifestContext::new(1, vec![], files);
    let parsed = parse_manifest(MANIFEST, &context).unwrap();
    assert_eq!(parsed.name, "tourism_mode");
    assert_eq!(parsed.version.to_string(), "1.0.0");
    assert!(parsed.warnings.is_empty(), "{:?}", parsed.warnings);
}

#[test]
fn cycle_commands_present_vanilla_hud_and_complete_a_sky_drop() {
    run(&format!(
        r#"
local hud,logs,invincible,teleports={{}},{{}},{{}},{{}}
_G.player_x,_G.player_y,_G.player_z=0,40,0
_G.in_vehicle=false
Util={{GetHandleByName=function(name) assert(name=='Saboteur'); return 101 end}}
Object={{
 GetPosition=function(h) assert(h==101); return player_x,player_y,player_z end,
 SetInvincible=function(h,on) assert(h==101); invincible[#invincible+1]=on; return true end,
 Teleport=function(h,x,y,z,heading) assert(h==101); teleports[#teleports+1]={{x=x,y=y,z=z,heading=heading}}; player_x,player_y,player_z=x,y,z; return true end,
 IsAlive=function(h) assert(h==101); return 1 end
}}
Actor={{GetVehicle=function(h) assert(h==101); return in_vehicle and 501 or 0 end}}
local runtime=factory({{
 hud=function(id,text,seconds) hud[#hud+1]={{id=id,text=text,seconds=seconds}}; return true end,
 log=function(id,level,text) logs[#logs+1]={{id=id,level=level,text=text}} end
}})
assert(runtime.load({{id='tourism_mode',config={{drop_height=210,show_hud=true}}}},[==[{TOURISM}]==]))
local ran,ok,index,total,name,phase=runtime.command('tourism.status')
assert(ran and ok and index==1 and total==4 and name=='Eiffel Tower' and phase=='ready')
local names={{'Notre-Dame','Arc de Triomphe','Sacré-Cœur','Eiffel Tower'}}
for _,expected in ipairs(names) do
 local called,accepted,at,title=runtime.command('tourism.next')
 assert(called and accepted and at>=1 and at<=4 and title==expected,title)
end
local called,accepted,at,title=runtime.command('tourism.select','notre_dame')
assert(called and accepted and at==2 and title=='Notre-Dame')
local bad,accepted_bad=runtime.command('tourism.select',5)
assert(bad and not accepted_bad)
in_vehicle=true
local vehicle_call,vehicle_ok=runtime.command('tourism.drop')
assert(vehicle_call and not vehicle_ok and #teleports==0 and #invincible==0)
in_vehicle=false
local drop_call,drop_ok=runtime.command('tourism.drop')
assert(drop_call and drop_ok and #teleports==1 and invincible[1]==true)
assert(teleports[1].y>=250 and teleports[1].heading==0)
local duplicate_call,duplicate_ok=runtime.command('tourism.drop')
assert(duplicate_call and not duplicate_ok and #teleports==1)
player_y=41
for _=1,5 do runtime.tick(0.5) end
assert(invincible[2]==false,'fall protection must be disabled after stable landing')
local final_call,final_ok,_,_,_,final_phase,visits=runtime.command('tourism.status')
assert(final_call and final_ok and final_phase=='ready' and visits==1)
local saw_tour,saw_fall,saw_landed=false,false,false
for _,row in ipairs(hud) do
 assert(#row.text<=120,'HUD line exceeds the vanilla prompt limit')
 if row.text:find('PARIS TOUR',1,true) then saw_tour=true end
 if row.text:find('SKY DROP',1,true) then saw_fall=true end
 if row.text:find('LANDED',1,true) then saw_landed=true end
end
assert(saw_tour and saw_fall and saw_landed)
assert(#logs>=2)
runtime.shutdown()
"#
    ));
}

#[test]
fn failed_native_teleport_disables_invincibility_and_does_not_leave_a_drop_active() {
    run(&format!(
        r#"
local calls={{}}
_G.player_x,_G.player_y,_G.player_z=0,40,0
Util={{GetHandleByName=function() return 9 end}}
Object={{
 GetPosition=function() return player_x,player_y,player_z end,
 SetInvincible=function(_,value) calls[#calls+1]='god:'..tostring(value); return true end,
 Teleport=function() error('inert teleport failure') end
}}
local runtime=factory({{hud=function() return true end}})
assert(runtime.load({{id='tourism_mode'}},[==[{TOURISM}]==]))
local ran,ok=runtime.command('tourism.drop')
assert(ran and not ok and calls[1]=='god:true' and calls[2]=='god:false')
local status,accepted,_,_,_,phase=runtime.command('tourism.status')
assert(status and accepted and phase=='ready')
runtime.shutdown()
"#
    ));
}
