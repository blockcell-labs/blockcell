function encode64(text) {
  let binary = '';
  for (const byte of new TextEncoder().encode(text)) binary += String.fromCharCode(byte);
  return btoa(binary);
}

const modes = {
  JSON: [['格式化',text=>JSON.stringify(JSON.parse(text),null,2)],['压缩',text=>JSON.stringify(JSON.parse(text))]],
  Base64: [['编码',encode64],['解码',text=>new TextDecoder('utf-8',{fatal:true}).decode(Uint8Array.from(atob(text),char=>char.charCodeAt(0)))]],
  URL: [['编码',encodeURIComponent],['解码',decodeURIComponent]]
};

export function activate(ctx) {
  const ui = ctx.ui;
  return ctx.views.register({id:'main',title:'开发者工具箱',location:'workspace',mount(container) {
    const error = ui.stack();
    const output = ui.textarea({label:'结果',rows:14,placeholder:'转换结果'});
    output.readOnly = true;
    const input = ui.textarea({label:'输入',rows:14,placeholder:'粘贴待处理的文本',onChange:reset});
    const actions = ui.row();
    const reuse = ui.button({label:'用作输入',disabled:true,onClick:()=>{input.value = output.value; reset(); input.focus();}});
    function reset() { output.value = ''; reuse.disabled = true; error.replaceChildren(); }
    function choose(mode) {
      reset();
      actions.replaceChildren(...modes[mode].map(([label,convert],index)=>ui.button({label,variant:index ? 'secondary':'primary',onClick:()=>{
        reset();
        try { output.value = convert(input.value); reuse.disabled = false; }
        catch { error.replaceChildren(ui.feedback({state:'error',title:`无法${label}`,description:`请检查 ${mode} 输入格式与字符编码`})); }
      }})));
    }
    choose('JSON');
    container.append(ui.page({children:[ui.header({title:'开发者工具箱',description:'仅本地处理 · URL 按单个参数转换',
      actions:[ui.segmented({label:'转换类型',options:Object.keys(modes),onChange:choose})]}),
      ui.grid({children:[ui.card({title:'输入',children:[input,actions]}),ui.card({title:'结果',children:[output,reuse]})]}),error]}));
    return ()=>container.replaceChildren();
  }});
}
