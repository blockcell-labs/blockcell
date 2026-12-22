const money = cents => `¥${(cents / 100).toFixed(2)}`;

export function activate(ctx) {
  const ui = ctx.ui;
  return ctx.views.register({id:'main',title:'个人记账',location:'workspace',mount(container) {
    const now = new Date();
    const today = new Date(now.getTime()-now.getTimezoneOffset()*60000).toISOString().slice(0,10);
    let entries = [];
    let editing;
    let saving = true;
    const date = ui.input({label:'日期',type:'date',value:today});
    const category = ui.select({label:'分类',options:['餐饮','交通','购物','住房','其他支出','收入']});
    const amount = ui.input({label:'金额',placeholder:'0.00'});
    amount.inputMode = 'decimal';
    const note = ui.input({label:'备注',placeholder:'选填'});
    note.maxLength = 80;
    const month = ui.input({label:'查看月份',value:today.slice(0,7),onChange:render});
    month.type = 'month';
    const report = ui.stack();
    const error = ui.stack();
    const cancel = ui.button({label:'取消编辑',onClick:reset});
    cancel.hidden = true;
    const save = ui.button({label:'记一笔',variant:'primary',disabled:true,onClick:()=>{
      const value = amount.value.trim();
      if (!date.value || !/^\d{1,8}(\.\d{1,2})?$/.test(value) || +value <= 0) return error.replaceChildren('请填写日期和正数金额，最多两位小数');
      const [whole, fraction=''] = value.split('.');
      const item = {date:date.value,category:category.value,cents:Number(whole)*100+Number(fraction.padEnd(2,'0')),note:note.value.trim()};
      commit([item,...entries.filter(entry=>entry !== editing)],item.date.slice(0,7));
    }});
    function reset() {
      editing = undefined;
      amount.value = note.value = '';
      cancel.hidden = true;
      save.textContent = '记一笔';
      error.replaceChildren();
    }
    async function commit(next, focusMonth) {
      if (saving) return;
      saving = save.disabled = true;
      try {
        await ctx.storage.set('entries',JSON.stringify(next));
        entries = next;
        if (focusMonth) month.value = focusMonth;
        if (focusMonth || !entries.includes(editing)) reset();
        render();
      } catch { error.replaceChildren('未保存，请检查存储空间后重试'); }
      finally { saving = save.disabled = false; }
    }
    function render() {
      const visible = entries.filter(entry=>entry.date.startsWith(month.value)).sort((first,second)=>second.date.localeCompare(first.date));
      const sums = new Map();
      let income = 0, expense = 0;
      const rows = visible.map(item=>{
        const incoming = item.category === '收入';
        if (incoming) income += item.cents;
        else {
          expense += item.cents;
          sums.set(item.category,(sums.get(item.category) || 0)+item.cents);
        }
        const edit = ui.iconButton({icon:'edit',label:'编辑记录',onClick:()=>{
          editing = item;
          category.value = item.category; date.value = item.date; amount.value = (item.cents/100).toFixed(2); note.value = item.note;
          save.textContent = '保存修改'; cancel.hidden = false; amount.focus();
        }});
        const remove = ui.iconButton({icon:'trash',label:'删除记录',onClick:()=>commit(entries.filter(entry=>entry !== item))});
        return [item.date,item.category,(incoming ? '+' : '−')+money(item.cents),item.note || '—',ui.row({children:[edit,remove]})];
      });
      report.replaceChildren(ui.grid({columns:3,children:[ui.metric({label:'收入',value:money(income)}),ui.metric({label:'支出',value:money(expense)}),
        ui.metric({label:'结余',value:money(income-expense)})]}));
      if (expense) report.append(ui.card({title:'支出分布',children:[ui.donut({label:'支出 / 元',items:Array.from(sums,([label,value])=>({label,value:value/100}))})]}));
      report.append(ui.card({title:'收支明细',children:[rows.length ? ui.table({label:'流水',columns:['日期','分类','金额','备注','操作'],rows}) : ui.feedback({title:'本月还没有记录'})]}));
    }
    const form = ui.card({title:'记录收支',children:[...[[date,'日期'],[category,'分类'],[amount,'金额（元）'],[note,'备注']].map(([control,label])=>ui.field({label,control})),
      ui.row({children:[save,cancel]}),error]});
    container.append(ui.page({children:[ui.header({title:'个人记账',description:'本地账本 · 人民币',actions:[month]}),ui.split({side:form,sideFirst:true,main:report})]}));
    ctx.storage.get('entries').then(value=>{
      entries = JSON.parse(value || '[]');
      render(); saving = save.disabled = false;
    }).catch(()=>error.replaceChildren('账本读取失败，为保护原数据已暂停写入'));
    return ()=>container.replaceChildren();
  }});
}
