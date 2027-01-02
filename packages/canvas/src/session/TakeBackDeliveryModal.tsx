import { useEffect, useState } from 'react';
import type { ReactElement } from 'react';
import type { DeliveryRecord, LinkedFolder, Session, TakeBackBlocked, TakeBackPreview } from '@prometheon/contracts';
import { useSessionStore } from '@prometheon/domain';
import type { RefusalText } from '@prometheon/domain';
import { Button, Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle, Icon, getLocale, translate, useI18n } from '@prometheon/ui';
import type { MessageKey, MessageParams } from '@prometheon/ui';
import { formatRefusal } from './sessionFormatters';

const tr = (key: MessageKey, params?: MessageParams): string => translate(getLocale(), key, params);

export interface TakeBackDeliveryModalProps {
  readonly session: Session;
  readonly folders: readonly LinkedFolder[];
  /** The project keeps the session's documents of record in the repository: they are committed again after. */
  readonly documentsOfRecord: boolean;
  readonly onClose: () => void;
  readonly onTakenBack: (text: string) => void;
}

const short = (commit: string): string => commit.slice(0, 7);
const when = (ms: number, locale: string): string =>
  new Intl.DateTimeFormat(locale, { month: 'short', day: 'numeric', hour: '2-digit', minute: '2-digit' }).format(ms);

function blockedText(blocked: TakeBackBlocked): { readonly text: string; readonly files: readonly string[] } {
  switch (blocked.outcome) {
    case 'refused': {
      const files = blocked.files ?? [];
      return { text: files.length > 0 ? `${blocked.reason}. ${tr('takeBack.inTheWay')}` : blocked.reason, files };
    }
    case 'conflict':
      return { text: tr('takeBack.conflict'), files: blocked.files };
    case 'already_taken_back':
      return { text: tr('takeBack.already', { commit: short(blocked.revert_commit) }), files: [] };
    default:
      return blocked satisfies never;
  }
}

/**
 * Takes back one past delivery with a single new commit. The preview is asked only when the
 * person picks a delivery; a blocked one shows why and offers no confirm.
 */
export function TakeBackDeliveryModal(props: TakeBackDeliveryModalProps): ReactElement {
  const { session, folders, documentsOfRecord, onClose, onTakenBack } = props;
  const { locale } = useI18n();
  const client = useSessionStore((s) => s.takeBackClient);
  const [deliveries, setDeliveries] = useState<readonly DeliveryRecord[] | null>(null);
  const [chosen, setChosen] = useState<DeliveryRecord | null>(null);
  const [preview, setPreview] = useState<TakeBackPreview | null>(null);
  const [error, setError] = useState<RefusalText | null>(client === null ? { code: null, said: tr('takeBack.needsDaemon'), detail: null } : null);
  const [busy, setBusy] = useState<boolean>(false);

  useEffect(() => {
    if (client === null) return undefined;
    let live = true;
    client.listDeliveries(session.id)
      .then((list) => { if (live) setDeliveries([...list].reverse()); })
      .catch((err: unknown) => { if (live) setError({ code: null, said: err instanceof Error ? err.message : tr('takeBack.unread'), detail: null }); });
    return () => { live = false; };
  }, [client, session.id]);

  const choose = (record: DeliveryRecord | null): void => {
    setChosen(record);
    setPreview(null);
    setError(null);
    if (record === null || client === null) return;
    client.previewTakeBack(session.id, record.delivery_id)
      .then(setPreview)
      .catch((err: unknown) => { setError({ code: null, said: err instanceof Error ? err.message : tr('takeBack.unworked'), detail: null }); });
  };

  const confirm = (): void => {
    if (chosen === null || busy) return;
    setBusy(true);
    setError(null);
    void useSessionStore.getState().takeBackDelivery(session.id, chosen.delivery_id).then((refused) => {
      setBusy(false);
      if (refused === null) onTakenBack(tr('takeBack.done', { branch: chosen.target_branch }));
      else setError(refused);
    });
  };

  const label = (record: DeliveryRecord): string => folders.find((f) => f.id === record.folder_id)?.label ?? record.target_branch;
  const cardTitle = (id: string): string => session.cards.find((c) => c.id === id)?.title ?? id;
  const blocked = preview?.blocked ?? null;

  return (
    <Dialog open onOpenChange={(open) => { if (!open && !busy) onClose(); }}>
      <DialogContent testId="take-back-dialog" showCloseButton={!busy}>
        <DialogHeader>
          <DialogTitle>{tr('takeBack.title')}</DialogTitle>
          <DialogDescription>{tr('takeBack.body')}</DialogDescription>
        </DialogHeader>
        <div className="flex min-h-0 flex-col gap-3 overflow-y-auto px-5 py-4 text-xs">
          {chosen === null ? (
            deliveries === null ? (
              error === null ? <p className="text-muted-foreground">{tr('takeBack.reading')}</p> : null
            ) : deliveries.length === 0 ? (
              <p data-testid="take-back-none" className="text-muted-foreground">{tr('takeBack.none')}</p>
            ) : (
              <ul className="flex flex-col gap-1">
                {deliveries.map((d) => (
                  <li key={d.delivery_id} className="flex items-center justify-between gap-3 rounded-md px-2 py-1.5 hover:bg-accent/50">
                    <span className="min-w-0 truncate">
                      <span className="font-medium text-foreground">{label(d)}</span>
                      <span className="text-muted-foreground">{` · ${d.target_branch} · `}</span>
                      <span className="tabular-nums text-muted-foreground">{`${when(d.delivered_at_utc_ms, locale)} · ${tr('plan.chainCards', { n: d.cards?.length ?? 0 })}`}</span>
                    </span>
                    {d.taken_back != null ? (
                      <span className="shrink-0 text-muted-foreground">{tr('takeBack.takenBack')}</span>
                    ) : (
                      <Button variant="secondary" size="xs" testId={`take-back-choose-${d.delivery_id}`} onClick={() => { choose(d); }}>{tr('turn.review')}</Button>
                    )}
                  </li>
                ))}
              </ul>
            )
          ) : (
            <>
              <Button variant="ghost" size="xs" disabled={busy} onClick={() => { choose(null); }} className="self-start">
                <Icon name="arrow-left" />
                {tr('takeBack.all')}
              </Button>
              {preview === null ? (error === null ? <p className="text-muted-foreground">{tr('takeBack.working')}</p> : null) : (
                <div data-testid="take-back-preview" className="flex flex-col gap-3">
                  <section>
                    <h3 className="mb-1 font-medium text-foreground">{tr('takeBack.commits')}</h3>
                    <p className="font-mono tabular-nums text-muted-foreground">{preview.commits.map(short).join('  ')}</p>
                  </section>
                  {preview.files.length > 0 ? (
                    <section>
                      <h3 className="mb-1 font-medium text-foreground">{tr('handover.files')}</h3>
                      <ul className="flex flex-col gap-0.5">
                        {preview.files.map((f) => (
                          <li key={f.path} className="flex justify-between gap-3">
                            <span className="truncate font-mono text-muted-foreground">{f.path}</span>
                            <span className="shrink-0 tabular-nums"><span className="text-status-success">{`+${String(f.insertions)}`}</span>{' '}<span className="text-status-error">{`−${String(f.deletions)}`}</span></span>
                          </li>
                        ))}
                      </ul>
                    </section>
                  ) : null}
                  {preview.cards.length > 0 ? (
                    <section>
                      <h3 className="mb-1 font-medium text-foreground">{tr('takeBack.cards')}</h3>
                      <ul className="list-inside list-disc text-foreground">{preview.cards.map((id) => <li key={id}>{cardTitle(id)}</li>)}</ul>
                    </section>
                  ) : null}
                  {documentsOfRecord && blocked === null ? (
                    <p data-testid="take-back-documents-note" className="text-muted-foreground">{tr('takeBack.documents')}</p>
                  ) : null}
                  {blocked !== null ? (
                    <div role="status" data-testid="take-back-blocked" className="flex gap-2 rounded-md bg-status-warning/10 px-3 py-2 text-status-warning">
                      <Icon name="alert-triangle" className="mt-0.5 size-3.5 shrink-0" aria-hidden="true" />
                      <div className="min-w-0">
                        <p>{blockedText(blocked).text}</p>
                        {blockedText(blocked).files.map((f) => <p key={f} className="truncate font-mono">{f}</p>)}
                      </div>
                    </div>
                  ) : null}
                </div>
              )}
            </>
          )}
          {error !== null ? (
            <div role="alert" data-testid="take-back-error" className="text-status-error">
              <p>{formatRefusal(error)}</p>
              {error.detail !== null ? <p className="text-muted-foreground">{error.detail}</p> : null}
            </div>
          ) : null}
        </div>
        <DialogFooter>
          <Button variant="ghost" size="sm" testId="take-back-cancel" disabled={busy} onClick={onClose}>{tr('ui.common.cancel')}</Button>
          {preview !== null && blocked === null ? (
            <Button variant="primary" size="sm" testId="take-back-confirm" disabled={busy} onClick={confirm}>{tr(busy ? 'takeBack.taking' : 'takeBack.go')}</Button>
          ) : null}
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
