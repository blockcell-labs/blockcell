export function createPluginUI(doc, catalog) {
  const version = 1;
  const paths = new Map(Object.entries(catalog.icons).map(([name, entry]) => [name, entry.path]));
  for (const [name, path] of Object.entries(catalog.ui)) paths.set(name, path);
  const registry = Object.create(null);
  const api = {version, registry, icons: Object.freeze([...paths.keys()])};
  let groupId = 0;

  function register(name, group, description, factory) {
    if (name in api) throw Error(`重复的 UI 组件：${name}`);
    registry[name] = Object.freeze({group, description, since: version});
    api[name] = factory;
  }

  function element(tag, kind, children = []) {
    const node = doc.createElement(tag);
    node.dataset.bcUi = String(version);
    node.className = `bc-${kind}`;
    for (const child of children) {
      if (child != null) node.append(child);
    }
    return node;
  }

  function labelOf(label) {
    if (typeof label !== 'string' || !label.trim()) throw TypeError('请提供非空的 label');
    return label;
  }

  function icon(name, {size = 18, label} = {}) {
    if (!paths.has(name)) throw TypeError(`未知图标：${name}`);
    const namespace = 'http://www.w3.org/2000/svg';
    const svg = doc.createElementNS(namespace, 'svg');
    const path = doc.createElementNS(namespace, 'path');
    const extent = String(Math.max(12, Math.min(96, Number(size) || 18)));
    svg.setAttribute('viewBox', '0 0 24 24');
    svg.setAttribute('width', extent);
    svg.setAttribute('height', extent);
    svg.setAttribute('stroke', 'currentColor');
    svg.setAttribute('stroke-width', '1.75');
    svg.setAttribute('stroke-linecap', 'round');
    svg.setAttribute('stroke-linejoin', 'round');
    svg.setAttribute('fill', 'none');
    svg.setAttribute('data-bc-ui', String(version));
    svg.setAttribute('class', 'bc-icon');
    if (label) {
      svg.setAttribute('role', 'img');
      svg.setAttribute('aria-label', label);
    } else svg.setAttribute('aria-hidden', 'true');
    path.setAttribute('d', paths.get(name));
    svg.append(path);
    return svg;
  }

  function heading({title, description, actions = []}, level) {
    const text = element('div', 'heading-text');
    if (title) text.append(element(level, 'title', [title]));
    if (description) text.append(element('p', 'muted', [description]));
    const head = element('div', 'header', [text]);
    if (actions.length) head.append(element('div', 'row', actions));
    return head;
  }

  register('icon', 'display', '内置线性 SVG 图标', icon);
  for (const [name, description] of [['page','工作区页面'], ['stack','纵向排列'], ['row','自动换行的横排'], ['toolbar','操作栏']]) {
    register(name, 'layout', description, ({children} = {}) => element('div', name, children));
  }
  register('grid', 'layout', '自适应网格，支持一至四列', ({columns = 2, children} = {}) => {
    if (![1, 2, 3, 4].includes(columns)) throw RangeError('columns 应为 1 到 4 的整数');
    const grid = element('div', 'grid', children);
    grid.dataset.columns = String(columns);
    return grid;
  });
  register('header', 'layout', '页面标题、说明与操作', options => heading(options, 'h1'));
  register('card', 'layout', '可带标题和操作的内容卡片', (options = {}) => {
    const card = element('section', 'card', options.children);
    if (options.title || options.description || options.actions?.length) card.prepend(heading(options, 'h2'));
    return card;
  });
  register('divider', 'layout', '区块分隔线', () => element('hr', 'divider'));
  register('badge', 'display', '短文本状态标签', ({text, tone = 'neutral'}) => {
    const badge = element('span', 'badge', [text]);
    badge.dataset.tone = tone;
    return badge;
  });
  register('list', 'display', '语义化列表', ({children} = {}) => element('ul', 'list', children));
  register('listItem', 'display', '含摘要与操作的列表行', ({title, description, leading, actions = []}) => {
    const text = element('div', 'heading-text', [element('strong', 'title', [title])]);
    if (description) text.append(element('p', 'muted', [description]));
    const item = element('li', 'list-item', [leading, text]);
    if (actions.length) item.append(element('div', 'row', actions));
    return item;
  });

  function button({label, icon: symbol, variant = 'secondary', disabled = false, onClick, type = 'button'}, compact) {
    labelOf(label);
    const node = element('button', 'button');
    node.type = type;
    node.disabled = disabled;
    node.dataset.variant = variant;
    if (symbol || compact) node.append(icon(symbol));
    if (compact) {
      node.setAttribute('aria-label', label);
      node.title = label;
      node.classList.add('bc-icon-button');
    } else node.append(label);
    if (onClick) node.addEventListener('click', onClick);
    return node;
  }
  register('button', 'action', '带文字的主操作或次操作', options => button(options, false));
  register('iconButton', 'action', '带无障碍名称的图标按钮', options => button({variant:'ghost', ...options}, true));

  function bind(control, options, property, event) {
    control.disabled = !!options.disabled;
    if (options.name) control.name = options.name;
    if (options.onChange) control.addEventListener(event, change => options.onChange(control[property], change));
  }

  function control(tag, options) {
    const node = element(tag, 'control');
    node.setAttribute('aria-label', labelOf(options.label));
    if (tag === 'select') {
      for (const choice of options.options) {
        const {value, label} = choiceOf(choice);
        const option = doc.createElement('option');
        option.value = value;
        option.textContent = label;
        node.append(option);
      }
    } else {
      if (tag === 'textarea') node.rows = options.rows ?? 4;
      else node.type = ['text','search','number','date','url','email','time'].includes(options.type) ? options.type : 'text';
      if (options.placeholder) node.placeholder = options.placeholder;
    }
    if (options.value != null) node.value = options.value;
    node.required = !!options.required;
    bind(node, options, 'value', tag === 'select' ? 'change' : 'input');
    return node;
  }
  function choiceOf(choice) {
    return typeof choice === 'string' ? {value:choice, label:choice} : choice;
  }
  for (const [name, description] of [['input','单行输入框'], ['textarea','多行输入框'], ['select','原生下拉选择']]) {
    register(name, 'form', description, options => control(name, options));
  }
  register('field', 'form', '表单标签、输入控件与提示', ({label, control, hint}) => {
    const field = element('label', 'field', [element('span', 'field-label', [labelOf(label)]), control]);
    if (hint) field.append(element('small', 'muted', [hint]));
    return field;
  });
  for (const name of ['checkbox', 'switch']) {
    register(name, 'form', name === 'switch' ? '开关' : '复选框', options => {
      const input = element('input', name);
      input.type = 'checkbox';
      input.checked = !!options.checked;
      if (name === 'switch') input.setAttribute('role', 'switch');
      bind(input, options, 'checked', 'change');
      return element('label', 'choice', [input, labelOf(options.label)]);
    });
  }
  register('segmented', 'form', '短选项的单选切换组', options => {
    const group = element('div', 'segmented');
    group.setAttribute('role', 'radiogroup');
    group.setAttribute('aria-label', labelOf(options.label));
    const name = options.name || `bc-segment-${++groupId}`;
    options.options.forEach((choice, index) => {
      const {label, value} = choiceOf(choice);
      const input = element('input', 'radio');
      input.type = 'radio';
      input.name = name;
      input.value = value;
      input.checked = options.value == null ? index === 0 : options.value === value;
      bind(input, options, 'value', 'change');
      group.append(element('label', 'segment', [input, element('span', 'segment-text', [label])]));
    });
    return group;
  });
  register('split', 'layout', '窄屏自动堆叠的主从布局', ({main, side, sideFirst = false}) => {
    const split = element('div', 'split', sideFirst ? [side, main] : [main, side]);
    if (sideFirst) split.dataset.side = 'first';
    return split;
  });
  register('feedback', 'display', '局部空状态、加载、错误或成功反馈', ({state = 'empty', title, description, actions = []} = {}) => {
    const defaults = {empty:'暂无数据', loading:'正在加载…', error:'加载失败', success:'已完成'};
    if (!Object.prototype.hasOwnProperty.call(defaults, state)) throw TypeError('未知反馈状态');
    const box = element('div', 'feedback');
    box.dataset.state = state;
    box.setAttribute('role', state === 'error' ? 'alert' : 'status');
    if (state === 'loading') box.append(element('div', 'skeleton'), element('div', 'skeleton'));
    box.append(element('strong', 'title', [title || defaults[state]]));
    if (description) box.append(element('div', 'muted', [description]));
    if (actions.length) box.append(api.row({children:actions}));
    return box;
  });
  register('metric', 'data', '指标卡与可选趋势说明', ({label, value, hint, tone, trend}) => {
    const copy = element('div', 'metric', [element('span', 'muted', [labelOf(label)]),
      element('strong', 'value', [value ?? '—'])]);
    if (hint) copy.append(api.badge({text:hint, tone}));
    return api.card({children:[api.toolbar({children:[copy, trend]})]});
  });
  register('progress', 'data', '目标进度', ({label, value, max = 100}) => {
    if (!Number.isFinite(max) || max <= 0) throw RangeError('max 必须为有限正数');
    if (!Number.isFinite(value)) throw TypeError('进度必须为有限数值');
    const bar = element('progress', 'progress');
    bar.setAttribute('aria-label', labelOf(label));
    bar.max = max;
    bar.value = value;
    return bar;
  });
  register('table', 'data', '支持节点单元格和局部横向滚动的数据表', ({label, columns, rows}) => {
    if (!columns.length || rows.some(row => row.length !== columns.length)) throw RangeError('表格列数不匹配');
    const table = element('table', 'table');
    table.setAttribute('aria-label', labelOf(label));
    const line = (cells, tag) => element('tr', 'table-row', cells.map(cell => element(tag, 'cell', [cell ?? '—'])));
    table.append(element('thead', 'table-head', [line(columns, 'th')]),
      element('tbody', 'table-body', rows.map(row => line(row, 'td'))));
    const frame = element('div', 'scroll', [table]);
    frame.tabIndex = 0;
    if (!rows.length) frame.append(api.feedback());
    return frame;
  });

  function shape(tag, attributes) {
    const node = doc.createElementNS('http://www.w3.org/2000/svg', tag);
    for (const [key, value] of Object.entries(attributes)) node.setAttribute(key, String(value));
    return node;
  }

  function plot({label, values, labels, type = 'line'}, compact) {
    labelOf(label);
    if (!['line','area','bar'].includes(type)) throw TypeError('未知图表 type');
    if (labels && labels.length !== values.length) throw RangeError('labels 和 values 长度不一致');
    if (!values.length) return compact ? element('span', 'muted', ['—']) : api.feedback();
    let low = type === 'bar' || type === 'area' ? 0 : values[0];
    let high = low;
    for (const value of values) {
      if (!Number.isFinite(value)) throw TypeError('图表仅接受有限数值');
      low = Math.min(low, value);
      high = Math.max(high, value);
    }
    const scale = Math.max(Math.abs(low), Math.abs(high)) || 1;
    const range = high / scale - low / scale;
    const heightAt = value => range ? 154 - 144 * (value / scale - low / scale) / range : 82;
    const width = 480 / values.length;
    const points = values.map((value, index) => [width * (index + .5), heightAt(value)]);
    const descriptions = values.map((value, index) => `${labels?.[index] ?? index + 1}: ${value}`);
    const svg = shape('svg', {viewBox:'0 0 480 164', preserveAspectRatio:'none', role:'img',
      'aria-label':`${label}，${descriptions.join('，')}`});
    if (!compact) {
      for (const position of [10,82,154]) svg.append(shape('line', {x1:0,x2:480,y1:position,y2:position,stroke:'var(--bc-border)','stroke-dasharray':'4 4'}));
    }
    const baseline = type === 'line' ? 154 : heightAt(0);
    if (type !== 'line' && low < 0 && high > 0) svg.append(shape('line',{x1:0,x2:480,y1:baseline,y2:baseline,stroke:'var(--bc-text-muted)'}));
    if (type === 'area') svg.append(shape('polygon', {points:`${width / 2},${baseline} ${points.join(' ')} ${480 - width / 2},${baseline}`,fill:'currentColor',opacity:.14}));
    if (type !== 'bar') svg.append(shape('polyline', {points:points.join(' '),fill:'none',stroke:'currentColor',
      'stroke-width':compact ? 1.8 : 2.5,'stroke-linejoin':'round','vector-effect':'non-scaling-stroke'}));
    const marks = [];
    points.forEach(([horizontal, vertical], index) => {
      if (compact && points.length > 1) return;
      const size = Math.min(48, width * .58);
      const mark = type === 'bar' ? shape('rect', {x:horizontal-size/2,y:Math.min(vertical,baseline),width:size,height:Math.abs(vertical-baseline),rx:3})
        : shape('circle',{cx:horizontal,cy:vertical,r:Math.min(3.5,width/2)});
      mark.setAttribute('fill','currentColor');
      marks.push(mark);
      svg.append(mark);
    });
    const frame = element('div', compact ? 'sparkline' : 'chart', [svg]);
    if (!compact) {
      const ticks = labels || values.map((_, index) => String(index + 1));
      const axis = element('div','axis');
      const count = Math.min(7, ticks.length);
      const shown = new Set(Array.from({length:count}, (_, index) => Math.round(index * (ticks.length - 1) / Math.max(1,count - 1))));
      let order = 0;
      ticks.forEach((tick,index) => {
        const slot = element('span','slot');
        if (shown.has(index)) {
          const text = element('span','tick',[tick]);
          text.title = tick;
          text.dataset.order = String(order++);
          slot.append(text);
        }
        axis.append(slot);
      });
      const readout = element('span','readout');
      readout.setAttribute('role','status');
      let active = -1;
      function highlight(index) {
        if (index === active) return;
        marks[active]?.removeAttribute('data-active');
        active = index;
        marks[active]?.setAttribute('data-active','true');
        readout.textContent = descriptions[active] ?? '';
        readout.dataset.side = index < values.length / 2 ? 'right' : 'left';
      }
      svg.setAttribute('tabindex','0');
      svg.addEventListener('pointermove', event => {
        const bounds = svg.getBoundingClientRect();
        if (bounds.width) highlight(Math.max(0, Math.min(values.length - 1, Math.floor((event.clientX - bounds.left) / bounds.width * values.length))));
      });
      svg.addEventListener('pointerleave', () => highlight(-1));
      svg.addEventListener('blur', () => highlight(-1));
      svg.addEventListener('keydown', event => {
        if (event.key === 'Escape') return highlight(-1);
        if (!['ArrowLeft','ArrowRight','Home','End'].includes(event.key)) return;
        event.preventDefault();
        highlight(event.key === 'Home' ? 0 : event.key === 'End' ? values.length - 1 :
          Math.max(0,Math.min(values.length - 1,active + (event.key === 'ArrowRight' ? 1 : -1))));
      });
      frame.append(axis,readout);
    }
    return frame;
  }
  register('chart', 'data', '折线、面积或柱状趋势图', options => plot(options, false));
  register('sparkline', 'data', '指标旁的迷你趋势线', options => plot(options, true));
  register('donut', 'data', '带总计与分类图例的环形图', ({label, items}) => {
    labelOf(label);
    let total = 0;
    for (const item of items) {
      labelOf(item.label);
      if (!Number.isFinite(item.value) || item.value < 0) throw RangeError('占比必须为非负有限数值');
      total += item.value;
    }
    if (!Number.isFinite(total)) throw RangeError('总计超出范围');
    if (!total) return api.feedback();
    const svg = shape('svg', {viewBox:'0 0 100 100','aria-hidden':'true'});
    const legend = element('div','legend');
    let offset = 0;
    items.forEach((item,index) => {
      const percent = item.value / total * 100;
      const color = `var(--bc-series-${index % 6 + 1})`;
      svg.append(shape('circle',{cx:50,cy:50,r:42,fill:'none',stroke:color,'stroke-width':12,
        pathLength:100,'stroke-dasharray':`${percent} 100`,'stroke-dashoffset':-offset,transform:'rotate(-90 50 50)'}));
      offset += percent;
      const dot = shape('svg',{width:10,height:10,'aria-hidden':'true'});
      dot.append(shape('circle',{cx:5,cy:5,r:5,fill:color}));
      legend.append(element('div','legend-item',[dot, item.label, element('strong','amount',[item.value]),
        element('span','muted',[`${percent.toFixed(1)}%`])]));
    });
    const digits = Math.max(...items.map(item => {
      const [base, exponent = '0'] = String(item.value).split('e');
      return (base.split('.')[1]?.length ?? 0) - Number(exponent);
    }));
    const formatted = String(digits > 0 && digits <= 100 ? Number(total.toFixed(digits)) : total);
    const amount = element('strong','value',[formatted]);
    if (formatted.length > 7) amount.dataset.long = 'true';
    amount.title = formatted;
    const center = element('div','total',[element('span','muted',[label]),amount]);
    return element('div','donut',[element('div','ring',[svg,center]),legend]);
  });
  Object.freeze(registry);
  return Object.freeze(api);
}
