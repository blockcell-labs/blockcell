import {readFileSync, writeFileSync} from 'node:fs';
import {fileURLToPath, pathToFileURL} from 'node:url';
import ts from 'typescript';
import {createPluginUI} from '../plugin-sdk/ui/components.js';

const sdk = new URL('../plugin-sdk/', import.meta.url);
const read = name => readFileSync(new URL(name, sdk), 'utf8');

function signatures() {
  const path = fileURLToPath(new URL('ui/index.d.ts', sdk));
  const program = ts.createProgram([path], {
    types: [], strict: true, resolveJsonModule: true, module: ts.ModuleKind.ESNext,
    moduleResolution: ts.ModuleResolutionKind.Bundler, target: ts.ScriptTarget.ES2022,
  });
  const checker = program.getTypeChecker();
  const source = program.getSourceFile(path);
  const diagnostics = [...program.getSyntacticDiagnostics(source), ...program.getSemanticDiagnostics(source)];
  if (diagnostics.length) throw Error(ts.flattenDiagnosticMessageText(diagnostics[0].messageText, '\n'));
  const factories = source.statements.find(node => ts.isInterfaceDeclaration(node) && node.name.text === 'ComponentFactories');
  function field(symbol) {
    const type = checker.getNonNullableType(checker.getTypeOfSymbolAtLocation(symbol, factories));
    const optional = symbol.flags & ts.SymbolFlags.Optional ? '?' : '';
    const choices = type.isUnion() && type.types.every(member => member.isLiteral()) && symbol.name !== 'icon'
      ? ':' + type.types.map(member => JSON.stringify(member.value)).sort().join('|') : '';
    return symbol.name + optional + choices;
  }
  return new Map(factories.members.map(method => {
    const params = method.parameters.map(param => {
      if (param.name.getText() !== 'options') return param.name.getText();
      const options = checker.getNonNullableType(checker.getTypeAtLocation(param));
      const fields = checker.getPropertiesOfType(options).map(field);
      if (!fields.length) throw Error(`Missing options: ${method.name.text}`);
      return `{${fields.join(',')}}`;
    });
    return [method.name.text, `ui.${method.name.text}(${params.join(',')})`];
  }));
}

export function uiPrompt() {
  const ui = createPluginUI({}, JSON.parse(read('icons.json')));
  const methods = signatures();
  const groups = new Map();
  for (const [name, entry] of Object.entries(ui.registry)) {
    if (!methods.has(name)) throw Error(`Missing UI declaration: ${name}`);
    if (!groups.has(entry.group)) groups.set(entry.group, []);
    groups.get(entry.group).push(methods.get(name));
    methods.delete(name);
  }
  if (methods.size) throw Error(`Unregistered UI: ${[...methods.keys()].join(', ')}`);
  return [
    `ctx.views.register; mount synchronously. const ui = ctx.ui (v${ui.version}, native DOM, no imports).`,
    'API notation only: ? means optional, | means choose one. Write plain JS. children/actions are arrays of nodes or text. options: strings or {label,value} objects. onChange(value,event); checkbox/switch yield boolean. onClick(event).',
    'Chart values: finite number[], labels: matching string[]. Donut items: {label,value}[] with nonnegative values. Table columns: string[], rows: arrays of cells (text or nodes).',
    ...Array.from(groups, ([group, calls]) => `${group}: ${calls.join('; ')}`),
    `ui.icons: ${ui.icons.join(',')}`,
  ].join('\n');
}

if (process.argv[1] && pathToFileURL(process.argv[1]).href === import.meta.url) {
  const source = read('capabilities.json');
  const previous = JSON.parse(source).capabilities['ui.workspace'];
  const prompt = uiPrompt();
  if (process.argv.includes('--write')) {
    const updated = source.replace(JSON.stringify(previous), () => JSON.stringify(prompt));
    if (JSON.parse(updated).capabilities['ui.workspace'] !== prompt) throw Error('Cannot update ui.workspace');
    writeFileSync(new URL('capabilities.json', sdk), updated);
  } else console.log(prompt);
}
