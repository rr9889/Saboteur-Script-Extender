//! Production game adapter through real Lua5.1/float, with in-memory native/engine/filesystem seams.
//! These tests do not access a game install or infer the engine callback ABI from function success.
use sabse_fakehost::lua::Lua;
use sabse_fakehost::vm::run_chunk;

const RUNTIME: &str = include_str!("../../sabse-core/lua/runtime.lua");
const ENGINE: &str = include_str!("../../sabse-core/lua/engine.lua");
const MENU: &str = include_str!("../../sabse-core/lua/menu.lua");
const ADAPTER: &str = include_str!("../../sabse-core/lua/game.lua");

const HOST: &str = r#"
NOW=100
LOGS={}
NATIVE_TICKS={}
 NATIVE_CALLS={}
REGISTRATIONS={}
REGISTER_COUNT=0
UNREGISTER_COUNT=0
KEYS={}
FILES={}
FILE_OPENS={}
REMOVE_COUNT=0
REMOVE_ALLOWED=true
STORE={}
TOKEN_COUNT=0
HUD_CALLS={}
CLEANUPS={}
SAVE_SLOTS={}
ACTIVE_SLOT='first'
ORIGINAL_SAVE_COUNT=0
ORIGINAL_LOAD_COUNT=0
SabTask={_tMiscSaveTable={game_owned='untouched'}}
SabTask.SaveGameCallback=function(...)
 ORIGINAL_SAVE_COUNT=ORIGINAL_SAVE_COUNT+1
 ORIGINAL_SAVE_ARGC=select('#',...)
 ORIGINAL_SAVE_ARGS={...}
 local snapshot={}
 for key,value in pairs(SabTask._tMiscSaveTable) do snapshot[key]=value end
 SAVE_SLOTS[ACTIVE_SLOT]=snapshot
 return 'saved',nil,'save-tail'
end
SabTask.LoadGameCallback=function(...)
 ORIGINAL_LOAD_COUNT=ORIGINAL_LOAD_COUNT+1
 ORIGINAL_LOAD_ARGC=select('#',...)
 ORIGINAL_LOAD_ARGS={...}
 SabTask._tMiscSaveTable={}
 for key,value in pairs(SAVE_SLOTS[ACTIVE_SLOT] or {game_owned='old-save'}) do
  SabTask._tMiscSaveTable[key]=value
 end
 return 'loaded',nil,'load-tail'
end
SABSEHost={
 Log=function(id,level,text) LOGS[#LOGS+1]={id,level,text} end,
 Clock=function() return NOW end,
 Key=function(key) return KEYS[key] and 1 or 0 end,
 Token=function() TOKEN_COUNT=TOKEN_COUNT+1;return 'test-token-'..TOKEN_COUNT end,
 Hud=function(id,text,seconds) HUD_CALLS[#HUD_CALLS+1]={id,text,seconds};return 1 end,
 Cleanup=function(id) CLEANUPS[#CLEANUPS+1]=id;return 1 end,
 Tick=function(dt) NATIVE_TICKS[#NATIVE_TICKS+1]=dt end,
 NativeCall=function(plugin,name,...)
  local args={...};NATIVE_CALLS[#NATIVE_CALLS+1]={plugin,name,unpack(args)}
  return 1,3.5,'native-reply',true
 end,
 ReadState=function(save,id) return STORE[save..'/'..id] end,
 WriteState=function(save,id,value) STORE[save..'/'..id]=value; return 1 end
}
Util={
 RegisterLuaUpdate=function(name)
  assert(type(_G[name])=='function','registered function not global')
  REGISTER_COUNT=REGISTER_COUNT+1;REGISTRATIONS[name]=_G[name]
 end,
 UnregisterLuaUpdate=function(name) UNREGISTER_COUNT=UNREGISTER_COUNT+1;REGISTRATIONS[name]=nil end
}
local production_open=io.open
io.open=function(name,mode)
 assert(mode=='rb','adapter should only read from this host filesystem seam')
 FILE_OPENS[name]=(FILE_OPENS[name] or 0)+1
 local text=FILES[name]
 if text==nil then return nil,'file absent' end
 return {read=function(self,what) assert(what=='*a');return text end,close=function() return true end}
end
os.remove=function(name)
 assert(name=='SABSE/command.lua')
 if not REMOVE_ALLOWED then return nil,'removal denied' end
 REMOVE_COUNT=REMOVE_COUNT+1
 FILES[name]=nil
 return true
end
loadfile=function(name)
 if name=='SABSE/runtime/engine.lua' then return function() return engine_factory end end
 if name=='SABSE/runtime/menu.lua' then return function() return menu_factory end end
 error('unexpected module path '..tostring(name))
end
local SABSEPlan={{id='alpha',dir='alpha',entry='main.lua',config={flag=true},settings={{key='flag',type='bool',default=true}}}}
FILES['SABSE/mods/alpha/main.lua']=[[
 SABSE.state.ticks=0
 SABSE.on('tick',function(dt)
  SABSE.state.ticks=SABSE.state.ticks+1
  SABSE.state.dt=dt
 end)
 SABSE.command('alpha.state',function() return SABSE.state.ticks,SABSE.state.dt end)
]]
local function count_logs(id,level)
 local count=0
 for _,line in ipairs(LOGS) do if line[1]==id and line[2]==level then count=count+1 end end
 return count
end
local function advance(seconds)
 NOW=NOW+seconds
 -- This observed game signature packs dt in a user table; the adapter uses monotonic host time.
 assert(REGISTRATIONS.SABSE_Tick)(nil,{[1]=seconds})
end
"#;

fn exercise(before: &str, after: &str) {
    let lua = Lua::new_with_stdlib().unwrap();
    let source = format!(
        "local engine_factory=(function()\n{ENGINE}\nend)()\n\
         local menu_factory=(function()\n{MENU}\nend)()\n\
         local factory=(function()\n{RUNTIME}\nend)()\n\
         local generation=3\n{HOST}\n{before}\n{ADAPTER}\n{after}"
    );
    run_chunk(&lua, "@game_adapter_v1.lua", &source).unwrap_or_else(|error| panic!("{error}"));
    assert_eq!(
        lua.top(),
        0,
        "production adapter must leave a balanced stack"
    );
}

#[test]
fn bootstrap_loads_plan_installs_tick_and_normalizes_observed_callback_arguments() {
    exercise(
        "",
        r#"
assert(SABSE.generation==3)
assert(REGISTER_COUNT==1 and UNREGISTER_COUNT==1)
assert(count_logs('core','ready')==1)
assert(#SABSE.snapshot().mods==1 and SABSE.snapshot().mods[1].id=='alpha')
local ok,n,dt=SABSE.command('alpha.state')
assert(ok and n==0 and dt==nil)
advance(0.025)
local passed,ticks,elapsed=SABSE.command('alpha.state')
assert(passed and ticks==1 and math.abs(elapsed-0.025)<0.0001)
assert(#NATIVE_TICKS==1 and math.abs(NATIVE_TICKS[1]-elapsed)<0.0001)
advance(5)
assert(select(3,SABSE.command('alpha.state'))==1,'large frame intervals must be clamped')
NOW=NOW-2
REGISTRATIONS.SABSE_Tick(nil,{[1]='invalid callback payload'})
assert(select(3,SABSE.command('alpha.state'))==0,'negative clock deltas must be clamped')
assert(#NATIVE_TICKS==3)
"#,
    );
}

#[test]
fn file_commands_are_consumed_once_and_removal_failure_never_executes_them() {
    exercise(
        "",
        r#"
COMMAND_RUNS=0
FILES['SABSE/command.lua']='COMMAND_RUNS=COMMAND_RUNS+1; return 42'
advance(0.05)
assert(COMMAND_RUNS==0 and FILES['SABSE/command.lua'])
advance(0.1)
assert(COMMAND_RUNS==1 and FILES['SABSE/command.lua']==nil and REMOVE_COUNT==1)
advance(0.2)
assert(COMMAND_RUNS==1 and count_logs('console','ok')==1)
FILES['SABSE/command.lua']='COMMAND_RUNS=COMMAND_RUNS+1'
REMOVE_ALLOWED=false
advance(0.2);advance(0.2)
assert(COMMAND_RUNS==1 and FILES['SABSE/command.lua'])
REMOVE_ALLOWED=true
advance(0.2)
assert(COMMAND_RUNS==2 and REMOVE_COUNT==2)
"#,
    );
}

#[test]
fn syntax_and_runtime_command_errors_are_attributed_without_stopping_native_ticks() {
    exercise(
        "",
        r#"
FILES['SABSE/command.lua']='this is invalid Lua'
advance(0.2)
assert(count_logs('console','syntax')==1)
FILES['SABSE/command.lua']='error("expected adapter command failure")'
advance(0.2)
assert(count_logs('console','error')==1)
assert(LOGS[#LOGS][3]:find('stack traceback:',1,true))
advance(0.2)
assert(#NATIVE_TICKS==3 and select(2,SABSE.command('alpha.state'))==3)
"#,
    );
}

#[test]
fn missing_and_broken_mods_do_not_prevent_healthy_mod_loading() {
    exercise(
        r#"
SABSEPlan[#SABSEPlan+1]={id='missing',dir='missing',entry='main.lua'}
SABSEPlan[#SABSEPlan+1]={id='broken',dir='broken',entry='main.lua'}
FILES['SABSE/mods/broken/main.lua']='error("intentional load failure")'
"#,
        r#"
assert(count_logs('missing','read-error')==1)
assert(count_logs('broken','load-error')==1)
assert(count_logs('core','ready')==1)
advance(0.1)
assert(select(2,SABSE.command('alpha.state'))==1 and #NATIVE_TICKS==1)
"#,
    );
}

#[test]
fn previous_generation_is_shutdown_before_replacement_and_keys_use_native_service() {
    exercise(
        r#"
local old=factory({})
assert(old.load({id='oldmod'}, [[SABSE.command('old.command',function() return 1 end)]]))
SABSE=old
KEYS[70]=true
"#,
        r#"
assert(not old.command('old.command'))
assert(SABSE.native.key_down(70)==true and SABSE.native.key_down(71)==false)
assert(select(1,SABSE.command('alpha.state')))
"#,
    );
}

#[test]
fn persistence_bridge_uses_string_save_identity_and_native_numeric_success_codes() {
    exercise(
        "",
        r#"
advance(0.2)
assert(SABSE.save('16777217'))
assert(STORE['16777217/alpha'] and not STORE['16777216/alpha'])
advance(0.2)
assert(select(2,SABSE.command('alpha.state'))==2)
assert(SABSE.restore('16777217'))
assert(select(2,SABSE.command('alpha.state'))==1)
SABSEHost.WriteState=function(save,id,json) return 0,'native disk write refused' end
local ok,why=SABSE.save('16777217')
assert(not ok and why:find('native disk write refused',1,true))
assert(count_logs('alpha','error')>=1)
"#,
    );
}

#[test]
fn native_call_bridge_preserves_scalar_results_and_attributes_refusals() {
    exercise(
        "",
        r#"
local number,text,flag=SABSE.native.call('example','echo',42,true,'hello')
assert(number==3.5 and text=='native-reply' and flag==true)
assert(NATIVE_CALLS[1][1]=='example' and NATIVE_CALLS[1][2]=='echo')
assert(NATIVE_CALLS[1][3]=='number' and NATIVE_CALLS[1][4]==42)
assert(NATIVE_CALLS[1][5]=='boolean' and NATIVE_CALLS[1][6]==1)
local original=SABSEHost.NativeCall
SABSEHost.NativeCall=function() return 0,'plugin refused call' end
local ok,err=pcall(SABSE.native.call,'example','missing')
assert(not ok and tostring(err):find('plugin refused call',1,true))
SABSEHost.NativeCall=original
"#,
    );
}

#[test]
fn settings_menu_edits_only_declared_values_and_persists_before_reload() {
    exercise(
        "",
        r#"
advance(0.1)
KEYS[123]=true;advance(0.1)
assert(SABSE.menu.opened and #HUD_CALLS>0)
KEYS[123]=false;advance(0.1)
KEYS[39]=true;advance(0.1)
assert(SABSEPlan[1].config.flag==false)
assert(STORE['settings/alpha'] and STORE['settings/alpha']:find('"flag":false',1,true))
assert(count_logs('alpha','config')==1)
assert(select(1,SABSE.command('alpha.state')))
KEYS[39]=false;advance(0.1)
KEYS[123]=true;advance(0.1)
assert(not SABSE.menu.opened and CLEANUPS[#CLEANUPS]=='sabse.menu')
local writes=STORE['settings/alpha']
local ok=select(1,SABSE.set_config('alpha','not_declared',true))
assert(not ok and STORE['settings/alpha']==writes)
"#,
    );
}

#[test]
fn save_callbacks_keep_stock_arguments_returns_and_restore_snapshot_or_fresh_legacy_state() {
    exercise(
        "",
        r#"
advance(0.2);advance(0.2)
local a,b,c=SabTask.SaveGameCallback('save-request',42)
assert(a=='saved' and b==nil and c=='save-tail')
assert(ORIGINAL_SAVE_COUNT==1 and ORIGINAL_SAVE_ARGC==2)
assert(ORIGINAL_SAVE_ARGS[1]=='save-request' and ORIGINAL_SAVE_ARGS[2]==42)
assert(SabTask._tMiscSaveTable.game_owned=='untouched')
local revision=SabTask._tMiscSaveTable.__SABSE_revision
assert(type(revision)=='string' and STORE[revision..'/alpha'])
assert(SABSE.json.decode(STORE[revision..'/alpha']).state.ticks==2)
advance(0.1)
assert(select(2,SABSE.command('alpha.state'))==3)
ACTIVE_SLOT='first'
local x,y,z=SabTask.LoadGameCallback('load-request')
assert(x=='loaded' and y==nil and z=='load-tail')
assert(ORIGINAL_LOAD_COUNT==1 and ORIGINAL_LOAD_ARGC==1 and ORIGINAL_LOAD_ARGS[1]=='load-request')
assert(select(2,SABSE.command('alpha.state'))==2,'save revision restores its state')
ACTIVE_SLOT='legacy'
SAVE_SLOTS.legacy={game_owned='old-save'}
SabTask.LoadGameCallback()
assert(select(2,SABSE.command('alpha.state'))==0,'legacy save starts fresh and cannot inherit the prior save state')
assert(SabTask._tMiscSaveTable.game_owned=='old-save' and SabTask._tMiscSaveTable.__SABSE_revision==nil)
"#,
    );
}

#[test]
fn save_callbacks_are_rehooked_when_the_game_republishes_them() {
    exercise(
        "",
        r#"
advance(0.1)
local replacement_save=function(...)
 ORIGINAL_SAVE_COUNT=ORIGINAL_SAVE_COUNT+1
 ORIGINAL_SAVE_ARGS={...}
 local snapshot={};for key,value in pairs(SabTask._tMiscSaveTable) do snapshot[key]=value end
 SAVE_SLOTS[ACTIVE_SLOT]=snapshot
 return 'replacement-saved',nil,'replacement-tail'
end
local replacement_load=function(...)
 ORIGINAL_LOAD_COUNT=ORIGINAL_LOAD_COUNT+1
 ORIGINAL_LOAD_ARGS={...}
 SabTask._tMiscSaveTable={}
 for key,value in pairs(SAVE_SLOTS[ACTIVE_SLOT] or {}) do SabTask._tMiscSaveTable[key]=value end
 return 'replacement-loaded',nil,'replacement-tail'
end
SabTask.SaveGameCallback=replacement_save
SabTask.LoadGameCallback=replacement_load
advance(0.1) -- the adapter must wrap newly published callbacks, not just its first observation
assert(SabTask.SaveGameCallback~=replacement_save and SabTask.LoadGameCallback~=replacement_load)
SABSE._apis.alpha.state.marker='callback-republication'
local a,b,c=SabTask.SaveGameCallback('replacement-save',9)
assert(a=='replacement-saved' and b==nil and c=='replacement-tail')
assert(ORIGINAL_SAVE_ARGS[1]=='replacement-save' and ORIGINAL_SAVE_ARGS[2]==9)
local revision=SabTask._tMiscSaveTable.__SABSE_revision
assert(type(revision)=='string' and STORE[revision..'/alpha'])
SABSE._apis.alpha.state.marker='mutated-after-save'
local x,y,z=SabTask.LoadGameCallback('replacement-load')
assert(x=='replacement-loaded' and y==nil and z=='replacement-tail')
assert(ORIGINAL_LOAD_ARGS[1]=='replacement-load')
assert(SABSE._apis.alpha.state.marker=='callback-republication')
"#,
    );
}

#[test]
fn required_dependencies_block_failed_mods_and_their_dependents() {
    exercise(
        r#"
SABSEPlan[#SABSEPlan+1]={id='broken_dep',dir='broken_dep',entry='main.lua',config={}}
SABSEPlan[#SABSEPlan+1]={id='consumer',dir='consumer',entry='main.lua',config={},deps={'broken_dep'}}
FILES['SABSE/mods/broken_dep/main.lua']='error("dependency failure")'
FILES['SABSE/mods/consumer/main.lua']='error("must never execute")'
"#,
        r#"
assert(count_logs('broken_dep','load-error')==1)
assert(count_logs('consumer','dependency-error')==1)
assert(FILE_OPENS['SABSE/mods/consumer/main.lua']==nil)
assert(select(2,SABSE.command('alpha.state'))==0)
"#,
    );
}
