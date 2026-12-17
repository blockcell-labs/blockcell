import { Decoration } from '@codemirror/view';
import { syntaxRanges } from '../../lib/syntax';

export function highlightCode(name: string, text: string) {
  return Decoration.set(syntaxRanges(name, text).map(({from, to, style}) =>
    Decoration.mark({class: `syntax-${style}`}).range(from, to)));
}
