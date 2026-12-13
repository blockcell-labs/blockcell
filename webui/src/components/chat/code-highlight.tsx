import PrismLight from 'react-syntax-highlighter/dist/esm/prism-light';
import oneDark from 'react-syntax-highlighter/dist/esm/styles/prism/one-dark';
import { refractor } from 'refractor';
import tsx from 'refractor/tsx';
import docker from 'refractor/docker';
import toml from 'refractor/toml';
import powershell from 'refractor/powershell';
import cmake from 'refractor/cmake';
import graphql from 'refractor/graphql';

for (const grammar of [tsx, docker, toml, powershell, cmake, graphql]) refractor.register(grammar);

const aliases: Record<string, string> = { 'c++': 'cpp', 'c#': 'csharp', 'f#': 'fsharp', 'objective-c': 'objectivec' };

export async function highlighterFor(label: string) {
  const name = label.toLowerCase();
  const language = Object.prototype.hasOwnProperty.call(aliases, name) ? aliases[name] : name;
  if (!refractor.registered(language)) {
    await import('refractor/all');
    if (!refractor.registered(language)) return null;
  }
  return function HighlightedCode({ code }: { code: string }) {
    return (
      <PrismLight
        language={language}
        style={oneDark}
        customStyle={{ margin: 0, borderTopLeftRadius: 0, borderTopRightRadius: 0, fontSize: '0.8rem' }}
      >
        {code}
      </PrismLight>
    );
  };
}
