const quotes = [
  ['苹果', 'AAPL', 'USD 218.35', '+2.31%'],
  ['特斯拉', 'TSLA', 'USD 342.16', '-1.28%'],
  ['英伟达', 'NVDA', 'USD 139.82', '+3.65%'],
  ['腾讯', '00700.HK', 'HKD 486.20', '+0.83%'],
];

export function activate(context) {
  return context.views.register({
    id: 'board',
    title: '我的股票看板',
    location: 'workspace',
    mount(container) {
      const doc = container.ownerDocument;
      const board = doc.createElement('section');
      board.className = 'stock-board';
      const title = doc.createElement('h2');
      title.textContent = '自选股 · 模拟行情，非实时数据';
      board.append(title);
      for (const [name, symbol, price, change] of quotes) {
        const card = doc.createElement('article');
        const label = doc.createElement('b');
        label.textContent = `${name} · ${symbol}`;
        const value = doc.createElement('strong');
        value.textContent = price;
        const delta = doc.createElement('span');
        delta.textContent = change;
        delta.className = change.startsWith('+') ? 'up' : 'down';
        card.append(label, value, delta);
        board.append(card);
      }
      container.replaceChildren(board);
      return () => board.remove();
    },
  });
}
