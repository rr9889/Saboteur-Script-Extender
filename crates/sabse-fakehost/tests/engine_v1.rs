//! Read-only engine facade contract and runnable sample mods in the real float Lua VM.
use sabse_fakehost::lua::Lua;
use sabse_fakehost::vm::run_chunk;
use sabse_modmodel::manifest::{parse_manifest, ManifestContext};

const ENGINE: &str = include_str!("../../sabse-core/lua/engine.lua");
const RUNTIME: &str = include_str!("../../sabse-core/lua/runtime.lua");
const STEALTH: &str = include_str!("../../../examples/mods/stealth_observer/main.lua");
const MISSION: &str = include_str!("../../../examples/mods/mission_pack/main.lua");
const CAMERA: &str = include_str!("../../../examples/mods/camera_tools/main.lua");

fn run(source: &str) {
    let lua = Lua::new_with_stdlib().unwrap();
    let combined = format!(
        "local engine_factory=(function()\n{ENGINE}\nend)()\nlocal factory=(function()\n{RUNTIME}\nend)()\n{source}"
    );
    run_chunk(&lua, "@engine_v1.lua", &combined).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(lua.top(), 0);
}

const STUBS: &str = r#"
local player,target,car=newproxy(),newproxy(),newproxy()
local generation=1
local px,py,pz=0,0,0
local disguised,escalation,key_down=false,0,false
local native_calls=0
local globals={
 Util={GetHandleByName=function(name)
   native_calls=native_calls+1
   if name=='Saboteur' then return player elseif name=='SurveyTarget' then return target end
 end,GetPlayersInterior=function() return 'Exterior' end},
 Object={
   GetPosition=function(h)
     native_calls=native_calls+1
     if h==player then return px,py,pz elseif h==target then return 10,0,0 end
     error('unexpected handle')
   end,
   GetAngle=function(h) assert(h==player or h==target); return 1.5 end,
   GetHealth=function(h) assert(h==player or h==target); return 100 end,
   IsAlive=function(h) assert(h==player or h==target); return 0 end
 },
 Actor={IsDisguised=function(h) assert(h==player or h==target); return disguised and 1 or 0 end,
        GetVehicle=function(h) assert(h==player); return car end},
 Suspicion={GetEscalation=function() return escalation end},
 FocusPt={GetForceCameraFocus=function() return 0 end}
}
local engine=engine_factory(globals,{generation=function() return generation end})
"#;

#[test]
fn facade_reports_capabilities_normalizes_flags_and_refuses_stale_handles() {
    run(&format!(
        r#"{STUBS}
assert(engine.capability('player') and engine.capability('position'))
assert(not engine.capability('made_up_operation'))
local ref=assert(engine.player())
assert(ref.name=='Saboteur')
assert(engine.position(ref).x==0 and engine.angle(ref)==1.5 and engine.health(ref)==100)
assert(engine.alive(ref)==false and engine.disguised(ref)==false and engine.camera_focus()==false)
assert(engine.vehicle(ref).handle==car)
local snapshot=engine.player_snapshot()
assert(snapshot.position.y==0 and snapshot.alive==false and next(snapshot.errors)==nil)
assert(engine.distance({{x=0,y=0,z=0}},{{x=3,y=4,z=0}})==5)
generation=2
local before=native_calls
local value,why=engine.position(ref)
assert(value==nil and why=='stale object generation' and native_calls==before)
assert(engine.position(engine.player()).x==0)
local missing=engine_factory({{}})
assert(not missing.capability('player') and not missing.player())
globals.Object.GetPosition=function() return 0/0,0,0 end
assert(not engine.position(engine.player()))
assert(not engine.named('../bad\0name'))
"#
    ));
}

#[test]
fn examples_have_valid_real_manifests() {
    let context = ManifestContext::new(1, vec![], vec!["main.lua".into()]);
    for (name, text) in [
        (
            "stealth_observer",
            include_str!("../../../examples/mods/stealth_observer/manifest.lua"),
        ),
        (
            "mission_pack",
            include_str!("../../../examples/mods/mission_pack/manifest.lua"),
        ),
        (
            "camera_tools",
            include_str!("../../../examples/mods/camera_tools/manifest.lua"),
        ),
    ] {
        let manifest = parse_manifest(text, &context).unwrap();
        assert_eq!(manifest.name, name);
        assert!(
            manifest.warnings.is_empty(),
            "{name}: {:?}",
            manifest.warnings
        );
        assert_eq!(manifest.entry, "main.lua");
    }
}

#[test]
fn three_examples_coexist_persist_complete_objective_and_cleanup() {
    run(&format!(
        r#"{STUBS}
local store,hud,logs={{}},{{}},{{}}
local runtime=factory({{
 engine=engine,
 log=function(id,level,text) logs[#logs+1]=id..':'..text end,
 hud=function(id,text,seconds) hud[#hud+1]={{id,text,seconds}}; return true end,
 key_down=function(key) assert(key==122); return key_down end,
 storage_write=function(save,id,data) store[save..':'..id]=data; return true end,
 storage_read=function(save,id) return store[save..':'..id] end
}})
assert(runtime.load({{id='stealth_observer'}},[==[{STEALTH}]==]))
assert(runtime.load({{id='mission_pack'}},[==[{MISSION}]==]))
assert(runtime.load({{id='camera_tools'}},[==[{CAMERA}]==]))
runtime.tick(1)
disguised=true; escalation=2; runtime.tick(1)
local ok,disguises,changes=runtime.command('stealth.stats')
assert(ok and disguises==1 and changes==1)
local ran,started=runtime.command('survey.start','SurveyTarget')
assert(ran and started)
runtime.tick(0.25)
local _,active,name,completed=runtime.command('survey.status')
assert(active and name=='SurveyTarget' and completed==0)
px=9; runtime.tick(0.25)
local _,active2,name2,completed2=runtime.command('survey.status')
assert(not active2 and name2=='SurveyTarget' and completed2==1)
key_down=true; runtime.tick(0.1); runtime.tick(0.1)
assert(select(2,runtime.command('photo.count'))==1,'held key must create one bookmark')
key_down=false; runtime.tick(0.1); key_down=true; runtime.tick(0.1)
assert(select(2,runtime.command('photo.count'))==2)
assert(runtime.save('save-id-12345678901234567890'))
runtime.shutdown()
assert(not runtime.command('stealth.stats') and not runtime.command('survey.status'))
assert(runtime.load({{id='stealth_observer'}},[==[{STEALTH}]==]))
assert(runtime.load({{id='mission_pack'}},[==[{MISSION}]==]))
assert(runtime.load({{id='camera_tools'}},[==[{CAMERA}]==]))
assert(runtime.restore('save-id-12345678901234567890'))
assert(select(2,runtime.command('stealth.stats'))==1)
assert(select(4,runtime.command('survey.status'))==1)
assert(select(2,runtime.command('photo.count'))==2)
assert(#hud>=4 and #logs>=5)
generation=2
runtime.tick(1) -- each query reacquires the player instead of retaining stale handles
"#
    ));
}
