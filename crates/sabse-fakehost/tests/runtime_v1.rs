//! Shared production Lua runtime executed in the game's float-ABI Lua build.
use sabse_fakehost::lua::Lua;
use sabse_fakehost::vm::run_chunk;

const RUNTIME: &str = include_str!("../../sabse-core/lua/runtime.lua");

fn exercise(source: &str) {
    let lua = Lua::new_with_stdlib().unwrap();
    let script = format!("local factory=(function()\n{RUNTIME}\nend)()\n{source}");
    run_chunk(&lua, "@runtime_v1.lua", &script).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(lua.top(), 0);
}

#[test]
fn mods_own_and_clean_events_timers_commands_and_hooks() {
    exercise(
        r#"
local logs={}
local runtime=factory({log=function(id,level,text) logs[#logs+1]={id,level,text} end})
local target={value=function(n) return n*2,nil,'tail' end}
_G.target=target
local original=target.value
local ok,a=runtime.load({id='alpha'}, [[
  accidental_global=42
  SABSE.state.ticks=0
  SABSE.on('tick',function(dt) SABSE.state.ticks=SABSE.state.ticks+1 end)
  SABSE.after(0.5,function() SABSE.state.timer=true end)
  SABSE.every(0.25,function() SABSE.state.repeats=(SABSE.state.repeats or 0)+1 end)
  SABSE.command('alpha.value',function(n) return n+1,nil,'result' end)
  SABSE.hook(target,'value',function(next,n) return next(n+1) end)
]])
assert(ok and _G.accidental_global==nil)
assert(a.capability('lua_mods') and not a.capability('persistence'))
assert(target.value(2)==6)
local passed,x,y,z=runtime.command('alpha.value',3)
assert(passed and x==4 and y==nil and z=='result')
runtime.tick(0.25); runtime.tick(0.25)
assert(a.state.ticks==2 and a.state.timer and a.state.repeats==2)
assert(runtime.disable('alpha'))
assert(target.value==original and target.value(2)==4)
runtime.tick(1)
assert(a.state.ticks==2 and a.state.repeats==2)
assert(not runtime.command('alpha.value',3))
assert(not pcall(a.after,0,function() end))
assert(runtime.load({id='beta'}, [[SABSE.command('alpha.value',function() return 'new owner' end)]]))
assert(select(2,runtime.command('alpha.value'))=='new owner')
runtime.shutdown()
assert(not runtime.command('alpha.value'))
"#,
    );
}

#[test]
fn callback_failure_is_attributed_contained_and_budgeted() {
    exercise(
        r#"
local logs={}
local runtime=factory({log=function(id,level,text) logs[#logs+1]={id,level,text} end},{error_budget=2})
local ok,a=runtime.load({id='broken'}, [[
 SABSE.on('damage',function() error('deliberate failure') end)
 SABSE.command('broken.command',function() return true end)
]])
assert(ok)
local ok2,b=runtime.load({id='healthy'}, [[
 SABSE.on('damage',function() SABSE.state.calls=(SABSE.state.calls or 0)+1 end)
]])
assert(ok2)
runtime.emit('damage'); runtime.emit('damage'); runtime.emit('damage')
assert(b.state.calls==3)
assert(not runtime.command('broken.command'))
local errorline
for _,line in ipairs(logs) do if line[1]=='broken' and line[2]=='error' then errorline=line[3] end end
assert(errorline:find('SABSE/mods/broken/main.lua',1,true))
assert(errorline:find('stack traceback:',1,true))
local snap=runtime.snapshot()
assert(not snap.mods[1].enabled and snap.mods[1].errors==2)
local syntaxok=runtime.load({id='syntax'},'this is not Lua')
assert(not syntaxok)
"#,
    );
}

#[test]
fn hooks_compose_once_and_restore_without_clobbering_external_changes() {
    exercise(
        r#"
local runtime=factory({}, {error_budget=1})
_G.counter=0
_G.target={run=function(n) counter=counter+1; return n*2,nil,'end' end}
local original=target.run
assert(runtime.load({id='first'}, [[
 SABSE.hook(target,'run',function(next,n)
   next(n+1)
   error('failed after original')
 end)
]]))
assert(runtime.load({id='second'}, [[
 SABSE.hook(target,'run',function(next,n) return next(n+2) end)
]]))
local a,b,c=target.run(2)
assert(a==10 and b==nil and c=='end' and counter==1)
assert(not runtime.snapshot().mods[1].enabled)
assert(target.run(2)==8 and counter==2)
runtime.disable('second'); assert(target.run==original)
assert(runtime.reload('second'))
local external=function() return 99 end
target.run=external
runtime.disable('second'); assert(target.run==external)
target.run=function() counter=counter+1; error('original error') end
assert(runtime.load({id='third'}, [[SABSE.hook(target,'run',function(next) return next() end)]]))
local before=counter
assert(not pcall(target.run))
assert(counter==before+1,'hook must not retry an original that raised an error')
"#,
    );
}

#[test]
fn reload_preserves_state_and_removes_old_registrations() {
    exercise(
        r#"
local runtime=factory({})
local ok,a=runtime.load({id='mod'}, [[
 SABSE.on('tick',function() SABSE.state.calls=(SABSE.state.calls or 0)+1 end)
 SABSE.command('mod.command',function() return 'old' end)
]])
assert(ok); runtime.tick(1); assert(a.state.calls==1)
local reloaded,b=runtime.reload('mod', [[
 SABSE.on('tick',function() SABSE.state.calls=(SABSE.state.calls or 0)+10 end)
 SABSE.command('mod.command',function() return 'new' end)
]])
assert(reloaded and b.state.calls==1)
runtime.tick(1); assert(b.state.calls==11 and a.state.calls==1)
assert(select(2,runtime.command('mod.command'))=='new')
"#,
    );
}

#[test]
fn persistence_roundtrips_save_identity_and_migrates_without_eval() {
    exercise(
        r#"
local store={}
local host={
 storage_write=function(save,mod,data) store[save..':'..mod]=data; return true end,
 storage_read=function(save,mod) return store[save..':'..mod] end
}
local runtime=factory(host)
local ok,a=runtime.load({id='progress',state_version=1},'')
assert(ok and a.capability('persistence'))
a.state.score=23; a.state.name='save \\ "test"'; a.state.flags={true,false}
assert(runtime.save('large-save-id-12345678901234567890'))
a.state.score=0; assert(runtime.restore('large-save-id-12345678901234567890'))
assert(a.state.score==23 and a.state.flags[2]==false)
assert(runtime.save('second-save')); a.state.score=4
assert(runtime.restore('unknown-save') and a.state.score==4)
runtime.disable('progress')
local newok,b=runtime.load({id='progress',state_version=2}, [[
 SABSE.migrate(function(old,state,new) assert(old==1 and new==2); state.score=state.score+1; return state end)
]])
assert(newok and runtime.restore('large-save-id-12345678901234567890') and b.state.score==24)
store['evil:progress']='return os.execute("malicious")'
local loaded,message=runtime.restore('evil')
assert(not loaded and message:find('JSON',1,true))
assert(b.state.score==24)
assert(not pcall(runtime.save,1234))
"#,
    );
}

#[test]
fn diagnostics_inspect_owned_runtime_resources_and_per_mod_performance() {
    exercise(
        r#"
local clock=0
local runtime=factory({clock=function() clock=clock+0.001;return clock end})
local loaded,api=runtime.load({id='diagnostic_probe'}, [[
 local target={value=function(n) return n+1 end}
 SABSE.hook(target,'value',function(next,n) return next(n)*2 end)
 SABSE.on('custom.event',function() SABSE.state.events=(SABSE.state.events or 0)+1 end)
 SABSE.every(0.2,function() SABSE.state.timers=(SABSE.state.timers or 0)+1 end)
 SABSE.command('probe.echo',function(n) return target.value(n) end)
]])
assert(loaded and api)
assert(runtime.profile(true))
local ran,value=runtime.command('probe.echo',3)
assert(ran and value==8)
runtime.emit('custom.event')
runtime.tick(0.2)
assert(api.state.events==1 and api.state.timers==1)
local report=runtime.diagnostics()
assert(report.profiling and report.api_version==1 and report.generation==1)
local mod
for _,item in ipairs(report.mods) do if item.id=='diagnostic_probe' then mod=item end end
assert(mod and mod.enabled and mod.performance.calls>=4 and mod.performance.total_seconds>0)
assert(mod.registered_resources==4 and mod.active_resources==4)
local function has(rows,predicate)
 for _,item in ipairs(rows) do if predicate(item) then return true end end
 return false
end
assert(has(report.events,function(item) return item.name=='custom.event' and item.count==1 and item.owners[1]=='diagnostic_probe' end))
assert(has(report.timers,function(item) return item.owner=='diagnostic_probe' and item.interval==0.2 end))
assert(has(report.commands,function(item) return item.name=='probe.echo' and item.owner=='diagnostic_probe' end))
assert(has(report.hooks,function(item) return item.key=='value' and item.count==1 and item.owners[1]=='diagnostic_probe' end))
local calls=mod.performance.calls
runtime.profile(false)
assert(not runtime.diagnostics().profiling)
runtime.command('probe.echo',4)
local after=runtime.diagnostics().mods[1].performance.calls
assert(after==calls,'disabled profiler must stop accumulating samples')
"#,
    );
}

#[test]
fn json_handles_unicode_null_and_rejects_ambiguous_or_invalid_data() {
    exercise(
        r#"
local json=factory({}).json
local x=json.decode('{"false":false,"null":null,"array":[1,null,3],"unicode":"\\uD83D\\uDE00"}')
assert(x['false']==false and x.null==json.null and x.array[2]==json.null and #x.unicode==4)
assert(json.encode(json.decode('[]'))=='[]')
assert(json.encode(json.array())=='[]')
assert(json.encode({b=2,a='hello\n'})=='{"a":"hello\\n","b":2}')
for _,s in ipairs({'01','+1','1.','1e','[1,]','{"a":1,"a":2}','null trailing','"\\uD800"','1e999'}) do
 assert(not pcall(json.decode,s),s)
end
local cycle={}; cycle.self=cycle
assert(not pcall(json.encode,cycle))
assert(not pcall(json.encode,math.huge))
assert(not pcall(json.encode,{[2]='sparse'}))
assert(not pcall(json.encode,function() end))
"#,
    );
}

#[test]
fn registrations_can_be_reused_and_cancelled_by_the_owner_only() {
    exercise(
        r#"
local runtime=factory({})
local ok,a=runtime.load({id='alpha'},'')
local ok2,b=runtime.load({id='beta'},'')
assert(ok and ok2)
for i=1,2048 do
 local id=a.after(1,function() error('cancelled timer ran') end)
 assert(not b.cancel(id) and a.cancel(id))
 local listener=a.on('test',function() end)
 assert(not b.off(listener) and a.off(listener))
end
runtime.tick(1)
assert(not pcall(runtime.tick,0/0))
assert(not pcall(runtime.tick,-1))
"#,
    );
}

#[test]
fn runaway_callback_budget_returns_control_and_restores_existing_debug_hook() {
    exercise(
        r#"
local runtime=factory({}, {instruction_budget=10000,error_budget=1})
local prior=function() end
debug.sethook(prior,'',100000)
assert(runtime.load({id='runaway'}, [[SABSE.command('spin',function() while true do end end)]]))
local ok,message=runtime.command('spin')
assert(not ok and message:find('instruction budget exceeded',1,true))
assert(debug.gethook()==prior)
debug.sethook()
assert(not runtime.snapshot().mods[1].enabled)
"#,
    );
}
