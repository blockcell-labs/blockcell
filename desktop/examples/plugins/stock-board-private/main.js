const quotes = [
  ['苹果', 'AAPL', 'USD 218.35', '+2.31%'],
  ['特斯拉', 'TSLA', 'USD 342.16', '-1.28%'],
  ['英伟达', 'NVDA', 'USD 139.82', '+3.65%'],
  ['腾讯', '00700.HK', 'HKD 486.20', '+0.83%'],
];

export async function activate({ storage, views }) {
  const saved = await storage.get('symbols');
  const selected = new Set(saved === null ? quotes.map(row => row[1]) : saved.split(',').filter(Boolean));
  return views.register({
    id: 'board', title: '我的股票看板', location: 'workspace',
    mount(container) {
      const doc = container.ownerDocument;
      const board = doc.createElement('section');
      board.className = 'stock-board';
      const title = doc.createElement('h2');
      title.textContent = '自选股 · 模拟行情，非实时数据';
      const controls = doc.createElement('fieldset');
      const reset = doc.createElement('button');
      reset.textContent = '恢复默认';
      const status = doc.createElement('p');
      status.setAttribute('role', 'status');
      const cards = doc.createElement('div');
      const render = () => {
        cards.replaceChildren();
        for (const [name, symbol, price, change] of quotes) {
          if (!selected.has(symbol)) continue;
          const card = doc.createElement('article');
          const label = doc.createElement('b');
          label.textContent = `${name} · ${symbol}`;
          const value = doc.createElement('strong');
          value.textContent = price;
          const delta = doc.createElement('span');
          delta.textContent = change;
          delta.className = change.startsWith('+') ? 'up' : 'down';
          card.append(label, value, delta);
          cards.append(card);
        }
        if (!cards.childElementCount) cards.textContent = '勾选上方股票，添加到自选。';
        for (const input of controls.querySelectorAll('input')) input.checked = selected.has(input.value);
      };
      async function save(defaults) {
        controls.disabled = true;
        status.textContent = '正在保存…';
        const symbols = defaults ? quotes.map(row => row[1]) : Array.from(controls.querySelectorAll('input:checked'), input => input.value);
        try {
          if (defaults) await storage.delete('symbols');
          else await storage.set('symbols', symbols.join(','));
          selected.clear();
          symbols.forEach(symbol => selected.add(symbol));
          status.textContent = '已保存到当前工作区';
        } catch {
          status.textContent = '保存失败，已恢复原选择。请重新打开插件后重试。';
        } finally {
          render();
          controls.disabled = false;
        }
      }
      for (const [name, symbol] of quotes) {
        const label = doc.createElement('label');
        const input = doc.createElement('input');
        input.type = 'checkbox';
        input.value = symbol;
        input.onchange = () => save(false);
        label.append(input, name);
        controls.append(label);
      }
      reset.onclick = () => save(true);
      controls.append(reset);
      board.append(title, controls, cards, status);
      container.replaceChildren(board);
      render();
      return () => board.remove();
    },
  });
}
