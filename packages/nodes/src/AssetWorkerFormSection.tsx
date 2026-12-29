import { useState } from 'react';
import type { ReactElement } from 'react';
import {
  ASSET_CANDIDATES_DEFAULT,
  ASSET_CANDIDATES_MAX,
  ASSET_TRIES_DEFAULT,
  ASSET_TRIES_MAX,
  ASSET_WAYS,
  assetWayBlockers,
  effectiveAssetPaths,
} from '@prometheon/contracts';
import type { AssetWay, AssetWorkerConfig, FolderAssetRules, HarnessCapabilities, LibraryItemId } from '@prometheon/contracts';
import { Button, FieldErrorText, FolderPickerModal, NativeSelect, part, useI18n } from '@prometheon/ui';
import type { FolderPickerModalProps } from '@prometheon/ui';
import { assetFolderProblemText, assetWayBlockerText } from './assetRuleText';
import { joinClassNames } from './classNames';
import { OutputPathField } from './OutputPathField';

/** What the Assets section needs from the project the agent is opened in; the canvas passes it. */
export interface AssetFolderHost {
  /** The project's folder on this machine: the picker starts there and a chosen folder is kept relative to it. */
  readonly projectRoot: string;
  /** The project's own folder for assets, proposed to a new asset worker. */
  readonly assetSubdir?: string | undefined;
  readonly onBrowse: FolderPickerModalProps['onBrowse'];
  /** The asset rules of the project's folder; left out or null means the default asset paths. */
  readonly assetRules?: FolderAssetRules | null | undefined;
  /** Adds a pattern to that folder's asset paths. */
  readonly onAddAssetPath?: ((pattern: string) => void) | undefined;
}

export interface AssetWorkerFormSectionProps {
  readonly block: AssetWorkerConfig;
  /** The chosen CLI's capabilities (empty when it is not known). */
  readonly capabilities: HarnessCapabilities;
  readonly libraryToolsOn: readonly LibraryItemId[];
  /** What keeps the block from being saved, by field. */
  readonly problemOf: (field: string) => string | undefined;
  readonly folderHost: AssetFolderHost | undefined;
  readonly submitting: boolean;
  readonly onChange: (next: AssetWorkerConfig) => void;
}

const FIELD = 'runtime.asset_worker';

function countOptions(max: number): readonly { readonly value: string; readonly label: string }[] {
  return Array.from({ length: max }, (_, n) => ({ value: String(n + 1), label: String(n + 1) }));
}

/** `picked` relative to the project's folder, or '' when it is not inside it. */
function relativeToProject(projectRoot: string, picked: string): string {
  const root = projectRoot.replace(/\\/g, '/').replace(/\/+$/, '');
  const path = picked.replace(/\\/g, '/').replace(/\/+$/, '');
  return path.startsWith(`${root}/`) ? path.slice(root.length + 1) : '';
}

export function AssetWorkerFormSection(props: AssetWorkerFormSectionProps): ReactElement {
  const { block, capabilities, libraryToolsOn, problemOf, folderHost, submitting, onChange } = props;
  const { t } = useI18n();
  const [pickerOpen, setPickerOpen] = useState<boolean>(false);
  const [watchRefusal, setWatchRefusal] = useState<string | null>(null);
  const blockers = assetWayBlockers({ ways: ASSET_WAYS }, capabilities, libraryToolsOn);
  const watchFolder = block.watch_folder ?? null;

  function toggleWay(way: AssetWay, on: boolean): void {
    const ways = ASSET_WAYS.filter((item) => (item === way ? on : block.ways.includes(item)));
    const dropsWatch = way === 'by_hand' && !on && watchFolder !== null;
    onChange({ ...block, ways, ...(dropsWatch ? { watch_folder: null } : {}) });
    if (dropsWatch) setWatchRefusal(null);
  }

  function handlePicked(picked: string): void {
    setPickerOpen(false);
    if (folderHost === undefined) return;
    const folder = relativeToProject(folderHost.projectRoot, picked);
    const problem = assetFolderProblemText(folder);
    setWatchRefusal(problem);
    if (problem === null) onChange({ ...block, watch_folder: folder });
  }

  const watchRow = (
    <div data-testid="asset-watch-folder" className="ml-6 flex flex-col gap-1 text-xs">
      <div className="flex flex-wrap items-center gap-2">
        {watchFolder !== null ? (
          <span className="text-muted-foreground">
            {t('assetWorker.watching')} <span className="font-mono text-foreground">{watchFolder}</span>
          </span>
        ) : null}
        <Button
          type="button"
          variant={watchFolder !== null ? 'link' : 'secondary'}
          size="xs"
          disabled={submitting || folderHost === undefined}
          testId="asset-watch-folder-choose"
          onClick={(): void => { setPickerOpen(true); }}
        >
          {t(watchFolder !== null ? 'assetWorker.change' : 'assetWorker.watch')}
        </Button>
        {watchFolder !== null ? (
          <Button
            type="button"
            variant="link"
            size="xs"
            disabled={submitting}
            testId="asset-watch-folder-clear"
            onClick={(): void => { setWatchRefusal(null); onChange({ ...block, watch_folder: null }); }}
          >
            {t('assetWorker.stopWatching')}
          </Button>
        ) : null}
      </div>
      {folderHost === undefined ? (
        <p className="text-2xs leading-4 text-muted-foreground">{t('assetWorker.openFromProject')}</p>
      ) : null}
      <FieldErrorText id="asset-watch-folder-error" testId="asset-watch-folder-error" message={watchRefusal ?? problemOf(`${FIELD}.watch_folder`)} />
    </div>
  );

  return (
    <section data-testid="asset-worker-section" className="space-y-4">
      <h2 className="text-sm font-semibold tracking-tight text-foreground">{t('assetWorker.title')}</h2>

      <fieldset className="space-y-1.5">
        <legend className="text-xs font-medium text-foreground">{t('assetWorker.ways')}</legend>
        <div className="flex flex-col gap-1.5 pt-1.5">
          {ASSET_WAYS.map((way) => {
            const checked = block.ways.includes(way);
            const blocker = blockers.find((item) => item.way === way);
            const reason = blocker === undefined ? undefined : assetWayBlockerText(way, blocker.reason);
            // A blocked way that is still chosen stays on so it can be taken off.
            const off = reason !== undefined && !checked;
            return (
              <div key={way} className="flex flex-col gap-1.5">
                <label className={joinClassNames('flex items-start gap-2.5 text-xs', off ? 'cursor-not-allowed' : 'cursor-pointer')}>
                  <input
                    {...part('checkbox', { state: { checked, disabled: submitting || off } })}
                    type="checkbox"
                    data-testid={`asset-way-${way}`}
                    checked={checked}
                    disabled={submitting || off}
                    onChange={(event): void => { toggleWay(way, event.currentTarget.checked); }}
                    className="mt-0.5 h-3.5 w-3.5 accent-primary"
                    {...(reason !== undefined ? { 'aria-describedby': `asset-way-${way}-reason` } : {})}
                  />
                  <span className="leading-relaxed">
                    <span className={off ? 'text-muted-foreground' : 'font-medium text-foreground'}>{t(`assetWorker.way.${way}`)}</span>
                    {reason !== undefined ? (
                      <span id={`asset-way-${way}-reason`} data-testid={`asset-way-${way}-reason`} className="ml-2 text-muted-foreground">
                        {reason}
                      </span>
                    ) : null}
                  </span>
                </label>
                {way === 'by_hand' && checked ? watchRow : null}
              </div>
            );
          })}
        </div>
        <FieldErrorText id="asset-ways-error" testId="asset-ways-error" message={problemOf(`${FIELD}.ways`)} />
      </fieldset>

      <OutputPathField
        id="asset-output-path"
        label={t('assetWorker.saveIn')}
        value={block.output_path}
        disabled={submitting}
        error={problemOf(`${FIELD}.output_path`)}
        assetPaths={folderHost !== undefined ? effectiveAssetPaths(folderHost.assetRules) : undefined}
        onAddAssetPath={folderHost?.onAddAssetPath}
        exampleWay={block.ways[0]}
        onChange={(next): void => { onChange({ ...block, output_path: next }); }}
      />

      <div className="grid grid-cols-2 gap-3">
        <NativeSelect
          id="asset-max-tries"
          testId="asset-max-tries"
          label={t('assetWorker.tries')}
          disabled={submitting}
          value={String(block.max_tries ?? ASSET_TRIES_DEFAULT)}
          options={countOptions(ASSET_TRIES_MAX)}
          error={problemOf(`${FIELD}.max_tries`)}
          onChange={(next): void => { onChange({ ...block, max_tries: Number(next) }); }}
        />
        <NativeSelect
          id="asset-candidates"
          testId="asset-candidates"
          label={t('assetWorker.candidates')}
          disabled={submitting}
          value={String(block.candidate_count ?? ASSET_CANDIDATES_DEFAULT)}
          options={countOptions(ASSET_CANDIDATES_MAX)}
          error={problemOf(`${FIELD}.candidate_count`)}
          onChange={(next): void => { onChange({ ...block, candidate_count: Number(next) }); }}
        />
      </div>

      <FieldErrorText id="asset-output-kind-error" testId="asset-output-kind-error" message={problemOf('output_contract.kind')} />

      {folderHost !== undefined ? (
        <FolderPickerModal
          isOpen={pickerOpen}
          title={t('assetWorker.watch')}
          initialPath={watchFolder !== null ? `${folderHost.projectRoot}/${watchFolder}` : folderHost.projectRoot}
          onBrowse={folderHost.onBrowse}
          onSelect={handlePicked}
          onClose={(): void => { setPickerOpen(false); }}
        />
      ) : null}
    </section>
  );
}
