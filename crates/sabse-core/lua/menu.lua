-- Owner-aware native HUD settings menu. Returns factory(host,options).
-- Required host services: key_down(vk), hud(owner,text,seconds), cleanup(owner), configs(), set_config(mod,key,value).
return function(host,options)
  options=options or {}
  local menu={opened=false,index=1}
  local owner=options.owner or 'sabse.menu'
  local toggle=options.toggle_key or 123 -- F12
  local last={}
  local keys={toggle,38,40,37,39,13,27}
  local rows={}
  local function call(fn,...)
    if type(fn)~='function' then return false,'menu service unavailable' end
    return pcall(fn,...)
  end
  local function update_rows()
    local ok,got=call(host.configs)
    rows={}
    if ok and type(got)=='table' then
      for _,row in ipairs(got) do
        if type(row)=='table' and type(row.mod)=='string' and type(row.key)=='string' then rows[#rows+1]=row end
      end
    end
    table.sort(rows,function(a,b) if a.mod==b.mod then return a.key<b.key else return a.mod<b.mod end end)
    menu.index=math.max(1,math.min(menu.index,#rows))
  end
  local message
  local function draw()
    local row=rows[menu.index]
    local text
    if message then text='SABSE: '..message
    elseif row then text=string.format('SABSE %d/%d %s.%s = %s | Up/Down select Left/Right edit F12 close',menu.index,#rows,row.mod,row.key,tostring(row.value))
    else text='SABSE settings: no loaded mod settings | F12 close' end
    call(host.hud,owner,text,1.5)
  end
  function menu.close()
    menu.opened=false
    call(host.cleanup,owner)
  end
  function menu.open()
    update_rows(); menu.opened=true; message=nil; draw()
  end
  local function edit(direction)
    local row=rows[menu.index]
    if not row then return end
    local value
    if row.type=='bool' or type(row.value)=='boolean' then value=not row.value
    elseif (row.type=='int' or row.type=='float' or type(row.value)=='number') and type(row.value)=='number' then
      local step=row.step or (row.type=='float' and 0.1 or 1)
      value=row.value+direction*step
      if row.min then value=math.max(row.min,value) end
      if row.max then value=math.min(row.max,value) end
      if row.type=='int' then value=math.floor(value+0.5) end
    elseif type(row.choices)=='table' and #row.choices>0 then
      local at=1; for i,v in ipairs(row.choices) do if v==row.value then at=i end end
      value=row.choices[(at-1+direction)%#row.choices+1]
    else message='This text setting is edited through config files'; return end
    local ran,ok,why=call(host.set_config,row.mod,row.key,value)
    if not ran or ok~=true then message=tostring(why or ok or 'configuration refused'); return end
    row.value=value
    message=nil
    update_rows()
  end
  function menu.tick()
    local edge={}
    for _,key in ipairs(keys) do
      local ok,down=call(host.key_down,key)
      down=ok and down==true
      edge[key]=down and not last[key]
      last[key]=down
    end
    if edge[toggle] then
      if menu.opened then menu.close() else menu.open() end
      return
    end
    if not menu.opened then return end
    if edge[27] then menu.close(); return end
    if edge[38] then menu.index=math.max(1,menu.index-1); message=nil end
    if edge[40] then menu.index=math.min(math.max(1,#rows),menu.index+1); message=nil end
    if edge[37] then edit(-1) end
    if edge[39] or edge[13] then edit(1) end
    draw()
  end
  return menu
end
