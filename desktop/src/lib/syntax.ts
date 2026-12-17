import Prism from 'prismjs';
import 'prismjs/components/prism-typescript';
import 'prismjs/components/prism-jsx';
import 'prismjs/components/prism-tsx';
import 'prismjs/components/prism-python';
import 'prismjs/components/prism-rust';
import 'prismjs/components/prism-markdown';
import 'prismjs/components/prism-diff';
import 'prismjs/components/prism-bash';
import 'prismjs/components/prism-powershell';
import 'prismjs/components/prism-sql';
import 'prismjs/components/prism-yaml';
import 'prismjs/components/prism-toml';
import 'prismjs/components/prism-ini';
import 'prismjs/components/prism-json';
import 'prismjs/components/prism-json5';
import 'prismjs/components/prism-go';
import 'prismjs/components/prism-java';
import 'prismjs/components/prism-kotlin';
import 'prismjs/components/prism-scala';
import 'prismjs/components/prism-c';
import 'prismjs/components/prism-cpp';
import 'prismjs/components/prism-csharp';
import 'prismjs/components/prism-swift';
import 'prismjs/components/prism-dart';
import 'prismjs/components/prism-markup-templating';
import 'prismjs/components/prism-php';
import 'prismjs/components/prism-ruby';
import 'prismjs/components/prism-lua';
import 'prismjs/components/prism-docker';
import 'prismjs/components/prism-makefile';
import 'prismjs/components/prism-nginx';
import 'prismjs/components/prism-graphql';
import 'prismjs/components/prism-protobuf';
import 'prismjs/components/prism-scss';
import 'prismjs/components/prism-less';

const aliases: Record<string, string> = {
  js: 'javascript', cjs: 'javascript', mjs: 'javascript', ts: 'typescript', mts: 'typescript', cts: 'typescript',
  py: 'python', pyw: 'python', pyi: 'python', rs: 'rust', html: 'markup', htm: 'markup', svg: 'markup',
  vue: 'markup', svelte: 'markup', md: 'markdown', mdx: 'markdown', patch: 'diff', conf: 'ini',
  jsonl: 'json', ndjson: 'json', ipynb: 'json', geojson: 'json',
  sh: 'bash', zsh: 'bash', bashrc: 'bash', zshrc: 'bash', ps1: 'powershell', psm1: 'powershell',
  yml: 'yaml', jsonc: 'json5', env: 'ini', properties: 'ini', cfg: 'ini', 'nginx.conf': 'nginx',
  h: 'c', cc: 'cpp', cxx: 'cpp', hpp: 'cpp', hh: 'cpp', cs: 'csharp', kt: 'kotlin', kts: 'kotlin',
  rb: 'ruby', dockerfile: 'docker', mk: 'makefile', gql: 'graphql', proto: 'protobuf', xml: 'markup',
};
const styles: Record<string, string> = {
  keyword: 'keyword', important: 'keyword', boolean: 'number', number: 'number', constant: 'number',
  string: 'string', char: 'string', regex: 'string', 'attr-value': 'string', datetime: 'string',
  function: 'function', builtin: 'function', 'function-name': 'function', 'class-name': 'type',
  tag: 'type', selector: 'type', variable: 'name', property: 'name', 'attr-name': 'name', key: 'name',
  operator: 'operator', punctuation: 'punctuation', comment: 'comment', prolog: 'comment',
  title: 'function', bold: 'keyword', url: 'string', code: 'string', inserted: 'string', deleted: 'invalid',
};

export function syntaxRanges(path: string, text: string) {
  const marks: {from: number; to: number; style: string}[] = [];
  const name = path.split('/').pop()!.toLowerCase();
  const ext = name.split('.').pop()!;
  const language = name.startsWith('dockerfile.') ? 'docker' : name.startsWith('.env.') ? 'ini' : aliases[name] ?? aliases[ext] ?? ext;
  const grammar = Prism.languages[language];
  if (!Object.hasOwn(Prism.languages, language) || !grammar || typeof grammar !== 'object') return marks;
  let offset = 0;
  function visit(token: Prism.TokenStream, style?: string) {
    if (typeof token === 'string') {
      const start = offset;
      offset += token.length;
      if (style && start < offset) marks.push({from: start, to: offset, style});
    } else if (Array.isArray(token)) {
      for (const child of token) visit(child, style);
    } else {
      const alias = Array.isArray(token.alias) ? token.alias[0] : token.alias;
      visit(token.content, styles[token.type] ?? (alias && styles[alias]) ?? style);
    }
  }
  try {
    visit(Prism.tokenize(text.slice(0, 128 * 1024), grammar));
    return marks;
  } catch { return []; }
}
