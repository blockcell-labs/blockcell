import { useEffect, useState } from 'react';
import { ArrowLeft, Loader2, RefreshCw, Save } from 'lucide-react';
import { getPluginConfig, updatePluginConfig } from '@/lib/api';
import { useT } from '@/lib/i18n';
import { ActionDialog } from '../action-dialog';
import { editPluginList, setOnlyMode, type PluginConfig, type PluginSelection } from '@/lib/plugin-selection';

export function PluginSettings({ onBack }: { onBack: () => void }) {
  const t = useT();
  const [config, setConfig] = useState<PluginConfig>();
  const [draft, setDraft] = useState<PluginSelection>({});
  const [loading, setLoading] = useState(true);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState('');
  const [message, setMessage] = useState('');
  const [query, setQuery] = useState('');
  const dirty = config && JSON.stringify(draft) !== JSON.stringify(config.selection);
  const busy = loading || saving;
  const [discard, setDiscard] = useState<'back' | 'refresh' | null>(null);
  function navigate(target: 'back' | 'refresh', confirmed = false) {
    if (dirty && !confirmed) return setDiscard(target);
    if (target === 'back') return onBack();
    setError('');
    setMessage('');
    setLoading(true);
  }

  useEffect(() => {
    if (!loading) return;
    let active = true;
    getPluginConfig().then(data => {
      if (!active) return;
      setConfig(data);
      setDraft(data.selection);
    }).catch(reason => {
      if (active) setError(String(reason));
    }).finally(() => {
      if (active) setLoading(false);
    });
    return () => { active = false; };
  }, [loading]);

  function edit(next: PluginSelection) {
    setDraft(next);
    setMessage('');
  }

  async function save() {
    if (!config || busy || !dirty) return;
    setSaving(true);
    setError('');
    try {
      const result = await updatePluginConfig(config.selection, draft);
      setMessage(result.message || t('plugins.saved'));
      setConfig(undefined);
      setLoading(true);
    } catch (reason) {
      setError(String(reason));
    } finally {
      setSaving(false);
    }
  }

  function status({ state, path }: { state: string; path?: string }) {
    const known = ['selected', 'not_compiled', 'excluded', 'not_included'].includes(state);
    return <span className={state === 'selected' ? 'text-emerald-600 dark:text-emerald-400' : 'text-muted-foreground'}>
      {known ? t(`plugins.${state}`) : state} {path && <code className="break-all">({path})</code>}
    </span>;
  }

  const plugins = config?.plugins.filter(plugin => plugin.id.toLowerCase().includes(query.trim().toLowerCase()));
  return (
    <div className="flex h-full flex-col text-sm">
      {discard && <ActionDialog title={t('plugins.title')} message={t('plugins.discard')}
        close={() => setDiscard(null)} confirm={() => navigate(discard, true)} />}
      <header className="flex flex-wrap items-center gap-2 border-b border-border px-4 py-3">
        <button title={t('common.back')} disabled={saving} onClick={() => navigate('back')} className="rounded p-2 hover:bg-accent"><ArrowLeft size={16} /></button>
        <h1 className="mr-auto text-lg font-semibold">{t('plugins.title')}</h1>
        <button title={t('common.refresh')} disabled={busy} className="rounded p-2 hover:bg-accent" onClick={() => navigate('refresh')}><RefreshCw size={16} className={loading ? 'animate-spin' : ''} /></button>
        <button disabled={!dirty || busy} onClick={save} className="flex items-center gap-2 rounded-md bg-primary px-3 py-2 text-primary-foreground disabled:opacity-50">
          {saving ? <Loader2 size={15} className="animate-spin" /> : <Save size={15} />}{t('common.save')}
        </button>
      </header>
      <div className="flex-1 space-y-4 overflow-y-auto p-5">
        {message && <p role="status" className="break-words text-emerald-600 dark:text-emerald-400">{message}</p>}
        {error && <p role="alert" className="break-words text-destructive">{error}</p>}
        {loading && <p role="status">{t('common.loading')}</p>}
        {config && <fieldset disabled={busy} className="min-w-0 space-y-3">
          {config.restartRequired && <p role="status" className="text-amber-700 dark:text-amber-400">{t('plugins.restart')}</p>}
          <div className="flex flex-wrap items-center justify-between gap-3">
            <label className="flex items-center gap-2 font-medium">
              <input type="checkbox" checked={draft.only !== undefined} onChange={event => edit(setOnlyMode(draft, event.target.checked))} />
              {t('plugins.onlyMode')}
            </label>
            <input type="search" aria-label={t('common.search')} placeholder={t('common.search')} value={query} onChange={event => setQuery(event.target.value)} className="w-full rounded-md border border-border bg-background px-3 py-2 sm:w-60" />
          </div>
          {draft.only?.length === 0 && <p className="text-amber-700 dark:text-amber-400">{t('plugins.emptyOnly')}</p>}
          <p className="text-xs text-muted-foreground">{t('plugins.savedState')}</p>
          {!plugins?.length && <p>{t('plugins.empty')}</p>}
          <div className="divide-y divide-border">
            {plugins?.map(plugin => (
              <div key={plugin.id} className="flex flex-wrap items-start justify-between gap-3 py-3">
                <div className="min-w-0 space-y-1 break-words text-xs">
                  <div className="flex flex-wrap items-baseline gap-2">
                    <code className="break-all text-sm font-semibold">{plugin.id}</code>
                    <span className="text-muted-foreground">{t(`plugins.${plugin.scope}`)}</span>
                    {status(plugin)}
                  </div>
                  {plugin.requires.length > 0 && <div>{t('plugins.requires')}: <code>{plugin.requires.join(', ')}</code></div>}
                  {Object.entries(plugin.agents).map(([agent, selection]) => (
                    <div key={agent}>Agent <code>{agent}</code>: {status(selection)}</div>
                  ))}
                </div>
                <div className="flex flex-wrap gap-4 text-xs">
                  {(['only', 'exclude'] as const).map(key => key === 'only' && !draft.only ? null : (
                    <label key={key} className="flex items-center gap-2 py-1">
                      <input type="checkbox" aria-label={`${plugin.id} ${t(`plugins.${key}`)}`} checked={draft[key]?.includes(plugin.id) ?? false}
                        onChange={event => edit(editPluginList(draft, key, plugin.id, event.target.checked))} />
                      {t(`plugins.${key}`)}
                    </label>
                  ))}
                </div>
              </div>
            ))}
          </div>
        </fieldset>}
      </div>
    </div>
  );
}
