use sabse_fakehost::lua::Lua;
use sabse_fakehost::vm::run_chunk;

#[test]
fn settings_menu_uses_owned_hud_input_edges_and_validated_config_callbacks() {
    let lua = Lua::new_with_stdlib().unwrap();
    let source = format!(
        r#"local factory=(function()
{}
end)()
local down={{}}
local settings={{enabled=false,count=3,label='name'}}
local shown,cleared,changes={{}},{{}},0
local menu=factory({{
 key_down=function(key) return down[key]==true end,
 hud=function(owner,text,seconds) assert(owner=='sabse.menu' and seconds==1.5); shown[#shown+1]=text; return true end,
 cleanup=function(owner) cleared[#cleared+1]=owner end,
 configs=function() return {{
   {{mod='sample',key='enabled',type='bool',value=settings.enabled}},
   {{mod='sample',key='count',type='int',value=settings.count,min=1,max=4}},
   {{mod='sample',key='label',type='string',value=settings.label}}
 }} end,
 set_config=function(mod,key,value) assert(mod=='sample'); settings[key]=value; changes=changes+1; return true end
}})
local function press(key) down[key]=true; menu.tick(); down[key]=false; menu.tick() end
press(123); assert(menu.opened and #shown>0)
press(39); assert(settings.count==4 and changes==1)
press(39); assert(settings.count==4) -- max respected
press(40); assert(menu.index==2)
down[13]=true; menu.tick(); menu.tick(); down[13]=false; menu.tick()
assert(settings.enabled==true and changes==3,'held key must edit only once')
press(40); press(13)
assert(shown[#shown]:find('text setting',1,true) and settings.label=='name')
press(27); assert(not menu.opened and cleared[#cleared]=='sabse.menu')
press(123); assert(menu.opened)
press(123); assert(not menu.opened)
assert(lua_not_a_real_global==nil)
"#,
        include_str!("../../sabse-core/lua/menu.lua")
    );
    run_chunk(&lua, "@menu_v1.lua", &source).unwrap();
    assert_eq!(lua.top(), 0);
}
