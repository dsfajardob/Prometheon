import { useEffect, useState } from 'react';
import type { ReactElement } from 'react';
import { Spec002ApiError, useLocalModelsStore } from '@prometheon/domain';
import type { WorkerApiClient } from '@prometheon/domain';
import { Badge, Button, Input, getLocale, translate, useI18n } from '@prometheon/ui';

export const LOCAL_MODEL_SERVER_PLACEHOLDER = 'http://127.0.0.1:1234/v1';

export interface LocalModelServerSettingsProps {
  readonly workerClient: Pick<WorkerApiClient, 'getSettings' | 'patchSettings' | 'checkLocalModels'>;
  readonly onDirtyChange?: ((dirty: boolean) => void) | undefined;
}

function ModelList(props: { readonly title: string; readonly models: readonly string[]; readonly testId: string }): ReactElement {
  const { t } = useI18n();
  return (
    <div data-testid={props.testId} className="flex flex-col gap-1.5">
      <span className="text-xs font-medium text-foreground">{props.title} <span className="tabular-nums text-muted-foreground">{props.models.length}</span></span>
      {props.models.length === 0
        ? <span className="text-[11px] text-muted-foreground">{t('localModels.noneListed')}</span>
        : <ul className="flex flex-wrap gap-1.5">{props.models.map((id) => <li key={id}><Badge tone="neutral">{id}</Badge></li>)}</ul>}
    </div>
  );
}

/** Settings > Local model server: the address of a server the user runs. An address only; no key is ever asked for. */
export function LocalModelServerSettings(props: LocalModelServerSettingsProps): ReactElement {
  const { workerClient, onDirtyChange } = props;
  const { t } = useI18n();
  const [saved, setSaved] = useState<string>('');
  const [draft, setDraft] = useState<string>('');
  const [saving, setSaving] = useState<boolean>(false);
  const [error, setError] = useState<string | null>(null);
  const probe = useLocalModelsStore((s) => s.probe);
  const checking = useLocalModelsStore((s) => s.checking);
  const dirty = draft.trim() !== saved;

  useEffect((): (() => void) => {
    let cancelled = false;
    workerClient.getSettings().then((settings) => {
      if (cancelled) return;
      const url = settings.local_model_server_url ?? '';
      setSaved(url);
      setDraft((typed) => (typed.trim().length > 0 ? typed : url));
    }).catch((): void => { if (!cancelled) setError(translate(getLocale(), 'settingsGeneral.readFailed')); });
    return (): void => { cancelled = true; };
  }, [workerClient]);
  useEffect((): void => { onDirtyChange?.(dirty); }, [dirty, onDirtyChange]);

  const save = async (): Promise<void> => {
    const url = draft.trim();
    setSaving(true);
    setError(null);
    try {
      const next = await workerClient.patchSettings({ local_model_server_url: url.length > 0 ? url : null });
      const stored = next.local_model_server_url ?? '';
      setSaved(stored);
      setDraft(stored);
    } catch (err: unknown) {
      setError(err instanceof Spec002ApiError ? (err.fields[0]?.message ?? err.detail) : translate(getLocale(), 'localModels.saveFailed'));
    } finally {
      setSaving(false);
    }
  };
  const check = (): void => {
    const url = draft.trim();
    void useLocalModelsStore.getState().check(workerClient, url.length > 0 ? url : undefined);
  };

  return (
    <div className="flex flex-col gap-4">
      <div className="flex flex-col gap-1">
        <h2 id="settings-section-local-models-heading" className="text-sm font-semibold tracking-tight text-foreground">{t('localModels.title')}</h2>
        <p className="text-xs leading-relaxed text-muted-foreground">{t('localModels.lead')}</p>
      </div>
      <div className="flex flex-wrap items-center gap-2">
        <Input
          type="url" value={draft} placeholder={LOCAL_MODEL_SERVER_PLACEHOLDER} ariaLabel={t('localModels.address')}
          ariaInvalid={error !== null} testId="local-model-server-url" className="h-8 max-w-80 font-mono text-xs"
          onChange={(event): void => { setDraft(event.target.value); setError(null); }}
        />
        <Button type="button" size="sm" variant="secondary" testId="local-model-server-check" disabled={checking} onClick={check}>
          {checking ? t('localModels.checking') : t('localModels.check')}
        </Button>
        {dirty ? <Button type="button" size="sm" variant="primary" testId="local-model-server-save" disabled={saving} onClick={(): void => { void save(); }}>{t('builder.save')}</Button> : null}
      </div>
      {error !== null ? <p role="alert" className="text-xs text-status-error">{error}</p> : null}
      {probe === null ? null : probe.status === 'reachable' ? (
        <div data-testid="local-model-server-readout" className="flex flex-col gap-3">
          <ModelList title={t('localModels.chat')} models={probe.chat_models} testId="local-model-server-chat" />
          <ModelList title={t('localModels.embedding')} models={probe.embedding_models} testId="local-model-server-embedding" />
        </div>
      ) : (
        <p data-testid="local-model-server-readout" role="status" className={probe.status === 'not_configured' ? 'text-xs text-muted-foreground' : 'text-xs text-status-warning'}>
          {probe.status === 'not_configured' ? t('localModels.notConfigured')
            : probe.status === 'unreachable' ? t('localModels.unreachable')
              : probe.message}
        </p>
      )}
    </div>
  );
}
