export function diagramSource(language: string, text: string, direction = 'TD') {
  const source = text.trim();
  if (!source || source.length > 50000) throw Error('图表为空或超过 5 万字符');
  if (/^---|%%\s*\{|(?:^|[;\n])\s*(?:click|links?|href|callback)\s|<\/?(?:img|script|iframe|object|a|style|svg|image)\b|(?:javascript|data|https?|file):|url\s*\(/i.test(source)) {
    throw Error('图表包含不支持的配置或外部资源');
  }
  if (language === 'mermaid' || /^(?:graph|flowchart)\s/i.test(source)) return source;
  const header = `flowchart ${direction}`;
  if (!source.includes('=>')) return `${header}\n${source}`;
  const nodes = new Map<string,string>();
  const output = [header];
  const links: string[] = [];
  for (const raw of source.split('\n')) {
    const line = raw.trim();
    if (!line || line.startsWith('%%')) continue;
    const definition = /^([\w-]+)\s*=>\s*(start|end|operation|subroutine|condition|inputoutput|input|output|parallel)\s*:\s*(.+)$/i.exec(line);
    if (!definition) { links.push(line); continue; }
    const [,id,type,text] = definition;
    if (nodes.has(id)) throw Error('流程图节点重复');
    const name = `node${nodes.size}`;
    nodes.set(id,name);
    const label = `"${text.split('|')[0].replaceAll('"','#quot;')}"`;
    const kind = type.toLowerCase();
    const shape = kind === 'condition' ? `{${label}}` : kind === 'start' || kind === 'end' ? `([${label}])`
      : kind === 'subroutine' ? `[[${label}]]` : /^(input|output)/.test(kind) ? `[/${label}/]` : `[${label}]`;
    output.push(name + shape);
  }
  for (const link of links) {
    const chain = link.split('->');
    if (chain.length < 2) throw Error('无法识别流程图连接');
    let previous = '';
    let branch = '';
    for (const step of chain) {
      const match = /^([\w-]+)(?:\(([^()]*)\))?$/.exec(step.trim());
      const node = match && nodes.get(match[1]);
      if (!node) throw Error('流程图引用了未定义的节点');
      if (previous) output.push(`${previous} -->${branch} ${node}`);
      previous = node;
      const condition = match[2]?.split(',')[0].trim();
      branch = condition && /^(yes|no|true|false|path\d+)$/i.test(condition) ? `|${condition}|` : '';
    }
  }
  return output.join('\n');
}
