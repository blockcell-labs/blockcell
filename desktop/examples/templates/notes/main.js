function parseNotes(text) {
  if (!text.trim()) return [];
  let data;
  try { data = JSON.parse(text); } catch { return [{title:'检索结果',body:text}]; }
  const items = Array.isArray(data) ? data : data?.notes || data?.results;
  if (!Array.isArray(items)) return [{title:'检索结果',body:text}];
  return items.map((item,index)=>({title:String(item?.title || `笔记 ${index+1}`),
    body:String(item?.content || item?.body || item?.snippet || JSON.stringify(item,null,2))}));
}

export function activate(ctx) {
  const ui = ctx.ui;
  return ctx.views.register({id:'main',title:'智能笔记助手',location:'workspace',mount(container) {
    const query = ui.input({label:'关键词',type:'search',placeholder:'搜索标题、正文或标签'});
    query.maxLength = 256;
    const notice = ui.stack();
    const results = ui.stack();
    const search = ui.button({label:'搜索',icon:'search',variant:'primary',disabled:true,onClick:run});
    let generation = 0;
    let closed = false;
    function show(items) {
      if (!items.length) return results.replaceChildren(ui.feedback({title:'没有匹配的笔记',description:'换一个关键词试试'}));
      const detail = ui.stack();
      function read(item) {
        const body = document.createElement('article');
        body.textContent = item.body;
        detail.replaceChildren(ui.card({title:item.title,children:[body]}));
      }
      const list = ui.stack();
      function narrow(value) {
        const keyword = value.trim().toLowerCase();
        const visible = items.filter(item=>`${item.title} ${item.body}`.toLowerCase().includes(keyword));
        list.replaceChildren(...visible.map(item=>ui.button({label:item.title,variant:'ghost',onClick:()=>{
          read(item);
          if (matchMedia('(max-width:740px)').matches) detail.scrollIntoView({block:'start'});
        }})));
        if (visible.length) read(visible[0]);
        else detail.replaceChildren(ui.feedback({title:'没有匹配项，请调整筛选'}));
      }
      const filter = ui.input({label:'筛选结果',placeholder:'在结果中查找',onChange:narrow});
      narrow('');
      results.replaceChildren(ui.split({sideFirst:true,side:ui.card({title:`匹配 ${items.length} 条`,children:[filter,list]}),main:detail}));
    }
    async function run() {
      const keyword = query.value.trim();
      if (!keyword || search.disabled) return;
      const ticket = ++generation;
      search.disabled = true;
      notice.replaceChildren('正在搜索…');
      try {
        const text = await ctx.mcp.call('locknote','search_notes',{query:keyword,limit:10});
        if (ticket !== generation) return;
        notice.replaceChildren(`搜索结果 · ${keyword}`);
        show(parseNotes(text));
      } catch (error) {
        if (ticket === generation) { results.replaceChildren(); notice.replaceChildren(`搜索失败：${error.message}，请重新搜索`); }
      } finally { if (ticket === generation) search.disabled = false; }
    }
    function state(status) {
      if (closed) return;
      generation++;
      search.disabled = status !== 'connected';
      if (!search.disabled) return notice.replaceChildren('已连接 · 输入关键词开始搜索');
      results.replaceChildren();
      const [label,method] = ['accessRequired','unauthorized'].includes(status) ? ['授权搜索','requestAccess'] :
        ['unconfigured','invalidCredentials','invalidEndpoint','missingTool'].includes(status) ? ['配置服务','openSettings'] :
        ['disconnected','disabled','timeout'].includes(status) ? ['重新连接','reconnect'] : ['重新检查','getStatus'];
      const reason = {accessRequired:'需要允许插件只读搜索',unauthorized:'当前智能体还没有搜索权限',
        unconfigured:'请先添加本机 MCP 服务',disabled:'服务已停用',disconnected:'请确认本机服务已启动',
        invalidCredentials:'请检查服务凭据',invalidEndpoint:'请检查服务地址',missingTool:'服务未提供搜索工具',
        timeout:'连接超时',gatewayUnavailable:'本地网关未连接',blocked:'当前策略不允许搜索',connecting:'正在连接服务'};
      notice.replaceChildren(ui.feedback({title:'Locknote 暂不可用',description:reason[status] || '无法读取服务状态，请稍后重试',actions:[ui.button({label,onClick:()=>check(method)})]}));
    }
    async function check(method) {
      notice.replaceChildren('正在检查 Locknote…');
      try { state(await ctx.mcp[method]('locknote')); } catch { state('error'); }
    }
    query.addEventListener('keydown',event=>{ if (event.key === 'Enter' && !event.isComposing) run(); });
    container.append(ui.page({children:[ui.header({title:'智能笔记助手',description:'Locknote · 只读搜索 · 最多 10 条'}),
      ui.row({children:[query,search]}),notice,results]}));
    const subscription = ctx.mcp?.onStatusChange?.('locknote',state);
    check('getStatus');
    return ()=>{ closed = true; generation++; subscription?.dispose(); container.replaceChildren(); };
  }});
}
