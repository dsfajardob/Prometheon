import { useState } from 'react';
import type { ReactElement } from 'react';
import type { BrowseDirectoryResponse, PluginCopyFailure, PluginPreview, PluginSourceRequest } from '@prometheon/contracts';
import { pluginErrorSentence } from '@prometheon/domain';
import type { PluginsApiClient } from '@prometheon/domain';
import { Button, DialogFooter, FolderPickerModal, Input } from '@prometheon/ui';
import { PluginTrustReview, incompatibleSentence } from './PluginTrustReview';

export interface PluginInstallBodyProps {
  readonly client: PluginsApiClient;
  readonly busy: boolean;
  readonly act: (name: string, change: () => Promise<readonly PluginCopyFailure[]>) => Promise<boolean>;
  readonly onDone: () => void;
  readonly onError: (message: string | null) => void;
  /** The host folder browser; without one only a typed location is offered. */
  readonly onBrowseDirectory?: ((path?: string, includeHidden?: boolean) => Promise<BrowseDirectoryResponse>) | undefined;
}

/** Install: a folder from the host picker or a Git URL, then the preview with its trust review, then one Install. */
export function PluginInstallBody(props: PluginInstallBodyProps): ReactElement {
  const { client, busy, act, onDone, onError, onBrowseDirectory } = props;
  const [looking, setLooking] = useState<boolean>(false);
  const [picking, setPicking] = useState<boolean>(false);
  const [location, setLocation] = useState<string>('');
  const [preview, setPreview] = useState<{ readonly source: PluginSourceRequest; readonly result: PluginPreview } | null>(null);
  const look = async (source: PluginSourceRequest): Promise<void> => {
    if (looking) return;
    onError(null); setLooking(true);
    try { setPreview({ source, result: await client.preview(source) }); } catch (err: unknown) { onError(pluginErrorSentence(err)); } finally { setLooking(false); }
  };
  const typed = (): PluginSourceRequest => {
    const loc = location.trim();
    return /^(https?:|ssh:|git@)/.test(loc) ? { kind: 'git', url: loc } : { kind: 'local_folder', path: loc };
  };
  const compat = preview?.result.compatibility;
  const ok = compat?.status === 'compatible' && preview?.result.pin != null;
  const install = async (): Promise<void> => {
    if (preview === null || !ok) return;
    const { source, result } = preview;
    if (await act(result.manifest.name, async () => { await client.install({ source, approved_review_hash: result.review_hash, expected_pin: result.pin ?? null }); return []; })) onDone();
  };
  return (
    <div className="space-y-3">
      <div className="flex items-center gap-2">
        <Input value={location} placeholder="Git URL or folder path" ariaLabel="Git URL or folder path" testId="plugin-install-location" onChange={(e): void => { setLocation(e.currentTarget.value); setPreview(null); }} />
        {onBrowseDirectory !== undefined
          ? <Button variant="secondary" size="sm" testId="plugin-install-choose-folder" disabled={looking} onClick={(): void => { setPicking(true); }}>Choose folder</Button> : null}
      </div>
      {preview !== null ? (
        <div className="space-y-2" data-testid="plugin-install-preview">
          <p className="text-sm text-foreground">{preview.result.manifest.name} <span className="text-xs text-muted-foreground tabular-nums">{preview.result.manifest.version}</span></p>
          {compat?.status === 'incompatible'
            ? <p className="text-xs text-muted-foreground" data-testid="plugin-install-incompatible">{incompatibleSentence(compat.reason)}</p>
            : <PluginTrustReview review={preview.result.trust_review} />}
        </div>
      ) : null}
      <DialogFooter>
        {preview === null
          ? <Button variant="primary" size="sm" testId="plugin-install-preview-button" disabled={looking || location.trim().length === 0} onClick={(): void => { void look(typed()); }}>Look at it</Button>
          : ok ? <Button variant="primary" size="sm" testId="plugin-install-confirm" disabled={busy} onClick={(): void => { void install(); }}>Install</Button> : null}
      </DialogFooter>
      {onBrowseDirectory !== undefined ? (
        <FolderPickerModal
          isOpen={picking} title="Choose the plugin's folder" onBrowse={onBrowseDirectory} onClose={(): void => { setPicking(false); }}
          onSelect={(path): void => { setPicking(false); setLocation(path); void look({ kind: 'local_folder', path }); }}
        />
      ) : null}
    </div>
  );
}
