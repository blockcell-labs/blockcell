import { Component, lazy, Suspense, type ComponentType, type ReactNode } from 'react';
import { LoadError, PageLoading } from '../components/ui';
import { store } from '../lib/store';
import type { RegisteredBuiltin } from './registry';

const pages: Record<RegisteredBuiltin['id'], ComponentType> = {
  'blockcell.evolution': lazy(() => import('../views/evolution').then(module => ({ default: module.EvolutionView }))),
};

function PluginFailure() {
  return <LoadError message="插件页面无法打开，请返回插件中心或重启应用。"
    retryLabel="返回插件中心" onRetry={() => store.setView('plugins')} />;
}

class PluginBoundary extends Component<{ children: ReactNode }, { failed: boolean }> {
  state = { failed: false };

  static getDerivedStateFromError() { return { failed: true }; }

  render() {
    return this.state.failed ? <PluginFailure /> : this.props.children;
  }
}

export function BuiltinView({ plugin }: { plugin: RegisteredBuiltin }) {
  const Page = pages[plugin.id];
  return <PluginBoundary>
    <Suspense fallback={<PageLoading label={plugin.name} />}><Page /></Suspense>
  </PluginBoundary>;
}
