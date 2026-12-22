export function activate(ctx) {
  const ui = ctx.ui;
  return ctx.views.register({id:'main',title:'自选股看板',location:'workspace',mount(container) {
    let stocks = [];
    let busy = true;
    const symbol = ui.input({label:'证券代码',placeholder:'例如 AAPL'});
    symbol.maxLength = 20;
    const price = ui.input({label:'现价',type:'number'});
    const close = ui.input({label:'昨收',type:'number'});
    const message = ui.stack();
    const board = ui.stack();
    const filter = ui.input({label:'筛选代码',type:'search',placeholder:'按代码筛选',onChange:render});
    const submit = ui.button({label:'添加或更新',variant:'primary',disabled:true,onClick:()=>{
      const code = symbol.value.trim().toUpperCase();
      if (!/^[A-Z0-9.-]{1,20}$/.test(code) || ![price,close].every(field=>field.value && Number.isFinite(+field.value) && +field.value >= 0)) {
        return message.replaceChildren('请填写代码及非负的现价和昨收');
      }
      save([{code,price:+price.value,close:+close.value,time:new Date().toLocaleString()},...stocks.filter(item=>item.code !== code)]);
    }});
    async function save(next) {
      if (busy) return;
      busy = submit.disabled = true;
      try {
        await ctx.storage.set('watchlist',JSON.stringify(next));
        stocks = next;
        symbol.value = price.value = close.value = filter.value = '';
        message.replaceChildren();
        render();
      } catch { message.replaceChildren('保存失败，原有列表未修改，请重试'); }
      finally { busy = submit.disabled = false; }
    }
    function render() {
      const visible = stocks.filter(item=>item.code.includes(filter.value.trim().toUpperCase()));
      const rows = visible.map(item=>{
        const change = item.close ? (item.price/item.close-1)*100 : null;
        const badge = ui.badge({text:change === null ? '—' : `${change > 0 ? '+' : ''}${change.toFixed(2)}%`,
          tone:!change ? 'neutral' : change > 0 ? 'success' : 'danger'});
        const edit = ui.iconButton({label:`编辑 ${item.code}`,icon:'edit',onClick:()=>{
          symbol.value=item.code; price.value=item.price; close.value=item.close; price.focus();
        }});
        const remove = ui.iconButton({label:`移除 ${item.code}`,icon:'trash',onClick:()=>save(stocks.filter(stock=>stock !== item))});
        return [item.code,item.price,item.close,badge,item.time,ui.row({children:[edit,remove]})];
      });
      board.replaceChildren(ui.grid({columns:3,children:[ui.metric({label:'当前自选',value:visible.length}),
        ui.metric({label:'上涨',value:visible.filter(item=>item.close && item.price>item.close).length}),
        ui.metric({label:'下跌',value:visible.filter(item=>item.price<item.close).length})]}),
        rows.length ? ui.table({label:'自选股',columns:['代码','现价','昨收','涨跌幅','录入时间','操作'],rows}) :
          ui.feedback({title:stocks.length ? '没有匹配的代码' : '添加第一只自选股',description:'相同代码再次录入将更新价格'}));
    }
    container.append(ui.page({children:[ui.header({title:'自选股看板',description:'手动录入 · 非实时行情 · 昨收为零时不计算涨跌幅'}),
      ui.card({children:[ui.grid({columns:3,children:[symbol,price,close].map(control=>ui.field({label:control.getAttribute('aria-label'),control}))}),submit,message]}),
      ui.card({title:'自选列表',actions:[filter],children:[board]})]}));
    ctx.storage.get('watchlist').then(value=>{
      stocks = JSON.parse(value || '[]');
      render();
      busy = submit.disabled = false;
    }).catch(()=>message.replaceChildren('无法读取自选股，已暂停写入，请重新打开'));
    return ()=>container.replaceChildren();
  }});
}
