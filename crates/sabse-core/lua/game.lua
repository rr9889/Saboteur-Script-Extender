-- Production adapter; factory, generation and SABSEPlan are provided by the native bridge.
assert(type(Util)=='table' and type(Util.RegisterLuaUpdate)=='function','engine Lua surface not ready')
local function pack(...) return {n=select('#',...),...} end
local function log(id,level,text) pcall(SABSEHost.Log,id,level,tostring(text)) end
local prior=rawget(_G,'SABSE')
if type(prior)=='table' then
 if type(prior._adapter_cleanup)=='function' then pcall(prior._adapter_cleanup) end
 if type(prior.shutdown)=='function' then pcall(prior.shutdown) end
end
local host={log=log,clock=SABSEHost.Clock,capabilities={['native.bridge']=true}}
host.key_down=function(key) return SABSEHost.Key(key)==1 end
host.storage_read=function(save,id) return SABSEHost.ReadState(save,id) end
host.storage_write=function(save,id,json) local ok,err=SABSEHost.WriteState(save,id,json);return ok==1,err end
host.hud=function(id,text,seconds)
 if type(SABSEHost.Hud)~='function' then return false,'native HUD unavailable' end
 local ok,err=SABSEHost.Hud(id,tostring(text),seconds or 4);return ok==1,err
end
host.cleanup=function(id) if type(SABSEHost.Cleanup)=='function' then SABSEHost.Cleanup(id) end end
local engine_factory=assert(loadfile('SABSE/runtime/engine.lua'))()
host.engine=engine_factory(_G,{generation=function() return generation end})
host.native={clock=SABSEHost.Clock,key_down=host.key_down}
function host.native.call(plugin,name,...)
 assert(type(SABSEHost.NativeCall)=='function','native function bridge unavailable')
 local args,tagged=pack(...),{}
 for i=1,args.n do
  local value=args[i];local kind=type(value)
  assert(kind=='nil' or kind=='boolean' or kind=='number' or kind=='string','native scalar required')
  tagged[#tagged+1]=kind
  if kind=='nil' then tagged[#tagged+1]=0
  elseif kind=='boolean' then tagged[#tagged+1]=value and 1 or 0
  else tagged[#tagged+1]=value end
 end
 local result=pack(SABSEHost.NativeCall(plugin,name,unpack(tagged)))
 if result[1]~=1 then error(tostring(result[2] or 'native call refused'),2) end
 return unpack(result,2,result.n)
end
local runtime,menu
local apis,loaded={},{}
local json=factory({}).json
local function finite(n) return type(n)=='number' and n==n and n~=math.huge and n~=-math.huge end
local function spec_for(mod,key)
 for _,spec in ipairs(mod.settings or {}) do if spec.key==key then return spec end end
end
local function valid_value(spec,value)
 if not spec then return false,'unknown setting' end
 local kind=spec.type
 if kind=='bool' then return type(value)=='boolean','expected boolean' end
 if kind=='string' then return type(value)=='string' and #value<=4096,'expected string <=4096 bytes' end
 if kind~='int' and kind~='float' then return false,'unsupported setting schema' end
 if not finite(value) then return false,'expected finite number' end
 if kind=='int' and value%1~=0 then return false,'expected integer' end
 if spec.min and value<spec.min then return false,'below minimum' end
 if spec.max and value>spec.max then return false,'above maximum' end
 return true
end
local function restore_config(mod)
 mod.config=mod.config or {}
 local ran,text,why=pcall(host.storage_read,'settings',mod.id)
 if not ran then log(mod.id,'config-error',text);return end
 if text==nil then if why then log(mod.id,'config-error',why) end;return end
 local decoded,data=pcall(json.decode,text)
 if not decoded or type(data)~='table' or data.version~=1 or type(data.values)~='table' then
  log(mod.id,'config-error',decoded and 'invalid settings envelope' or data);return
 end
 for key,value in pairs(data.values) do
  local ok,err=valid_value(spec_for(mod,key),value)
  if ok then mod.config[key]=value else log(mod.id,'config-error',key..': '..tostring(err)) end
 end
end
for _,mod in ipairs(SABSEPlan) do restore_config(mod) end
local function dependency(dep)
 if type(dep)=='string' then return dep,false end
 if type(dep)=='table' then return dep.name or dep.id,dep.optional==true end
 return nil,false
end
local function missing_dependency(mod)
 for _,dep in ipairs(mod.deps or mod.dependencies or {}) do
  local name,optional=dependency(dep)
  if name and not optional and loaded[name]~=true then return name end
 end
end
local function read_source(mod)
 local file,err=io.open('SABSE/mods/'..mod.dir..'/'..mod.entry,'rb')
 if not file then return nil,err end
 local source=file:read('*a');file:close();return source
end
local function disable_dependents()
 local changed=true
 while changed do
  changed=false
  for _,mod in ipairs(SABSEPlan) do
   if loaded[mod.id] and missing_dependency(mod) then
    runtime.disable(mod.id,'required dependency unavailable');apis[mod.id]=nil;loaded[mod.id]=false;changed=true
    log(mod.id,'dependency-error','required dependency unavailable')
   end
  end
 end
end
local function set_config(id,key,value)
 local mod
 for _,candidate in ipairs(SABSEPlan) do if candidate.id==id then mod=candidate;break end end
 if not mod or not loaded[id] then return false,'mod unavailable' end
 local valid,why=valid_value(spec_for(mod,key),value)
 if not valid then return false,why end
 local values={};for k,v in pairs(mod.config) do values[k]=v end;values[key]=value
 local saved,err=host.storage_write('settings',id,json.encode({version=1,values=values}))
 if not saved then log(id,'config-error',err or 'storage refused');return false,err end
 mod.config[key]=value
 local source,readerr=read_source(mod)
 if not source then log(id,'reload-error',readerr);return false,readerr end
 local ok,api=runtime.reload(id,source)
 loaded[id]=ok==true;apis[id]=ok and api or nil
 if not ok then disable_dependents();return false,api end
 log(id,'config','applied '..key..' and reloaded mod');return true
end
local function config_rows()
 local out={}
 for _,mod in ipairs(SABSEPlan) do
  if loaded[mod.id] then
   for _,spec in ipairs(mod.settings or {}) do
    out[#out+1]={mod=mod.id,key=spec.key,type=spec.type,value=mod.config[spec.key],min=spec.min,max=spec.max,step=spec.step,choices=spec.choices}
   end
  end
 end
 return out
end
local function rebuild(revision)
 if menu then menu.close() end
 if runtime then runtime.shutdown() end
 apis,loaded={},{}
 runtime=factory(host,{generation=generation})
 runtime.engine=host.engine;runtime.native=host.native
 runtime._apis=apis;runtime._load_status=loaded;runtime.configs=config_rows;runtime.set_config=set_config
 SABSE=runtime
 for _,mod in ipairs(SABSEPlan) do
  local missing=missing_dependency(mod)
  if missing then loaded[mod.id]=false;log(mod.id,'dependency-error','required dependency unavailable: '..missing)
  else
   local source,err=read_source(mod)
   if source then
    local ok,api=runtime.load({id=mod.id,entry=mod.entry,config=mod.config,state_version=mod.state_version},source)
    loaded[mod.id]=ok==true;apis[mod.id]=ok and api or nil
    if not ok then log(mod.id,'load-error',api) end
   else loaded[mod.id]=false;log(mod.id,'read-error',err) end
  end
 end
 if type(revision)=='string' and #revision>0 then
  local ok,why=runtime.restore(revision);if not ok then log('core','restore-error',why) end
 end
 local menu_file,menu_error=loadfile('SABSE/runtime/menu.lua')
 if menu_file then
  local ok,menu_factory=pcall(menu_file)
  if ok and type(menu_factory)=='function' then
   menu=menu_factory({key_down=host.key_down,hud=host.hud,cleanup=host.cleanup,configs=config_rows,set_config=set_config})
   runtime.menu=menu
  else log('core','menu-error',menu_factory) end
 else log('core','menu-error',menu_error) end
end
rebuild()
-- The stock save stream is positional. Metadata belongs inside its existing misc table only.
local save_owner,original_save,original_load,save_wrapper,load_wrapper
local function prepare_save(owner)
 local misc=owner._tMiscSaveTable
 if type(misc)~='table' then log('core','save-error','misc save table unavailable');return end
 misc.__SABSE_revision=nil -- no stale revision may attach to a newer game snapshot on failure
 local uid=SABSEHost.Token()
 assert(type(uid)=='string' and #uid>0,'native save token must be a string')
 local ok,why=runtime.save(uid)
 if not ok then log('core','save-error',why);return end
 misc.__SABSE_revision=uid;log('core','save','revision '..uid)
end
local function install_save_hooks()
 if type(SabTask)~='table' then return end
 if save_owner~=SabTask then
  save_owner=SabTask;original_save=nil;original_load=nil;save_wrapper=nil;load_wrapper=nil
 end
 local current_save=save_owner.SaveGameCallback
 if type(current_save)=='function' and current_save~=save_wrapper then
  local owner,previous=save_owner,current_save
  original_save=previous
  save_wrapper=function(...)
   local ok,why=pcall(prepare_save,owner)
   if not ok then
    if type(owner._tMiscSaveTable)=='table' then owner._tMiscSaveTable.__SABSE_revision=nil end
    log('core','save-error',why)
   end
   return previous(...)
  end
  save_owner.SaveGameCallback=save_wrapper
 end
 local current_load=save_owner.LoadGameCallback
 if type(current_load)=='function' and current_load~=load_wrapper then
  local owner,previous=save_owner,current_load
  original_load=previous
  load_wrapper=function(...)
   local result=pack(previous(...))
   local misc=owner._tMiscSaveTable
   local revision=type(misc)=='table' and misc.__SABSE_revision or nil
   if revision~=nil and type(revision)~='string' then log('core','restore-error','invalid revision metadata');revision=nil end
   local ok,why=pcall(rebuild,revision);if not ok then log('core','restore-error',why) end
   return unpack(result,1,result.n)
  end
  save_owner.LoadGameCallback=load_wrapper
 end
end
local function adapter_cleanup()
 if menu then menu.close() end
 if save_owner then
  if save_owner.SaveGameCallback==save_wrapper then save_owner.SaveGameCallback=original_save end
  if save_owner.LoadGameCallback==load_wrapper then save_owner.LoadGameCallback=original_load end
 end
end
install_save_hooks()
local last=SABSEHost.Clock()
local last_poll=last
SABSE_Tick=function()
 local now=SABSEHost.Clock();local dt=math.max(0,math.min(now-last,1));last=now
 runtime.tick(dt);SABSEHost.Tick(dt)
 if menu then menu.tick() end
 install_save_hooks()
 runtime._adapter_cleanup=adapter_cleanup
 if now-last_poll>=0.1 then
  last_poll=now
  local file=io.open('SABSE/command.lua','rb')
  if file then
   local source=file:read('*a');file:close()
   if source~='' then
    local remove_ok=os.remove('SABSE/command.lua')
    if remove_ok then
     local fn,err=loadstring(source,'@SABSE/command.lua')
     if fn then local ok,res=xpcall(fn,debug.traceback);log('console',ok and 'ok' or 'error',res)
     else log('console','syntax',err) end
    end
   end
  end
 end
end
runtime._adapter_cleanup=adapter_cleanup
Util.UnregisterLuaUpdate('SABSE_Tick');Util.RegisterLuaUpdate('SABSE_Tick')
log('core','ready','generation '..generation..' runtime and tick installed')
