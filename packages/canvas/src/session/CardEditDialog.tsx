import { useEffect, useState } from 'react';
import type { FormEvent, ReactElement, ReactNode } from 'react';
import type { AgentProfile, CreateSessionCardRequest, LinkedFolder, Session, SessionCard, UpdateSessionCardRequest } from '@prometheon/contracts';
import { ownerRoutesKey, useAppSettingsStore, useSessionStore } from '@prometheon/domain';
import { Button, Dialog, DialogContent, DialogFooter, DialogHeader, DialogTitle, FIELD_CLASS, getLocale, part, translate, useI18n } from '@prometheon/ui';
import type { MessageKey, MessageParams } from '@prometheon/ui';
import { ownerLabel } from './sessionFormatters';

const tr = (key: MessageKey, params?: MessageParams): string => translate(getLocale(), key, params);

export interface CardEditDialogProps {
  readonly session: Session;
  readonly agents: readonly AgentProfile[];
  /** The Backlog card to edit; `null` creates a new Backlog card. */
  readonly card: SessionCard | null;
  /** The writable folders of the session a card may go to; none hides the choice. */
  readonly folders: readonly LinkedFolder[];
  readonly onClose: () => void;
}

/** The user's display name when one is set, else You. Recorded in the session only, never passed to Git. */
function recordedName(): string {
  const name = useAppSettingsStore.getState().settings.profile?.display_name?.trim() ?? '';
  return name.length > 0 ? name : 'You';
}

const list = (text: string): string[] => text.split(',').map((t) => t.trim()).filter((t) => t.length > 0);

function Row(props: { readonly label: string; readonly children: ReactNode }): ReactElement {
  return (
    <label className="flex flex-col gap-1 text-xs font-medium text-foreground">
      {props.label}
      {props.children}
    </label>
  );
}

/**
 * Creates a Backlog card, or edits one the run does not hold. Every refusal of the daemon is
 * shown here in its own words (a held card, a cycle, a missing owner route).
 */
export function CardEditDialog(props: CardEditDialogProps): ReactElement {
  const { session, agents, card, folders, onClose } = props;
  useI18n();
  const [title, setTitle] = useState(card?.title ?? '');
  const [brief, setBrief] = useState(card?.brief ?? '');
  const [criteria, setCriteria] = useState(card?.acceptance_criteria ?? '');
  const [tags, setTags] = useState((card?.tags ?? []).join(', '));
  const [deps, setDeps] = useState((card?.depends_on_codes ?? []).join(', '));
  const [group, setGroup] = useState(card?.group_name ?? '');
  // '' lets the daemon pick the folder.
  const [folder, setFolder] = useState(card?.folder_id ?? '');
  // A new card's owner: a route, by its place in that folder's routes, when owners are checked;
  // else an agent of the session, by name. An edit leaves the owner to the Plan.
  const [owner, setOwner] = useState('');
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const routes = useSessionStore((state) => state.ownerRoutes[ownerRoutesKey(session.id, folder || null)]) ?? [];
  const ownersChecked = useSessionStore((state) => state.ownersChecked[session.id] === true);
  const ownerRefusal = useSessionStore((state) => state.ownerRouteRefusal);
  useEffect(() => {
    if (card === null) void useSessionStore.getState().loadOwnerRoutes(session.id, folder || null);
  }, [card, session.id, folder]);

  const create = async (): Promise<boolean> => {
    const tagList = list(tags);
    const route = ownersChecked && owner !== '' ? routes[Number(owner)] : undefined;
    if (route?.tag != null && !tagList.includes(route.tag)) tagList.push(route.tag);
    const ownerName = ownersChecked ? route?.agent_name : owner || undefined;
    const req: CreateSessionCardRequest = {
      title: title.trim(),
      brief: brief.trim() || title.trim(),
      acceptance_criteria: criteria.trim() || null,
      column: 'Backlog',
      group_name: group.trim() || null,
      tags: tagList,
      depends_on_codes: list(deps),
      assigned_agent_name: ownerName ?? null,
      ...(folder !== '' ? { folder_id: folder } : {}),
      author_name: recordedName(),
      round: session.current_round,
    };
    return (await useSessionStore.getState().addCard(session.id, req)) !== null;
  };

  const edit = async (opened: SessionCard): Promise<boolean> => {
    const store = useSessionStore.getState();
    // Compared with the card as the store holds it now: an earlier Save may have changed part of it.
    const current = store.sessions.find((s) => s.id === session.id)?.cards.find((c) => c.id === opened.id) ?? opened;
    // Only what changed is sent: a write that changes nothing is no edit.
    const req: UpdateSessionCardRequest = {
      ...(title.trim() !== current.title ? { title: title.trim() } : {}),
      ...(brief.trim() !== current.brief.trim() ? { brief: brief.trim() } : {}),
      ...(criteria.trim() !== (current.acceptance_criteria ?? '') ? { acceptance_criteria: criteria.trim() } : {}),
      ...(list(tags).join(',') !== current.tags.join(',') ? { tags: list(tags) } : {}),
      ...(group.trim() !== (current.group_name ?? '') ? { group_name: group.trim() } : {}),
      ...(folder !== (current.folder_id ?? '') ? { folder_id: folder } : {}),
    };
    let wrote = false;
    if (Object.keys(req).length > 0) {
      if ((await store.updateCard(session.id, current.id, req)) === null) return false;
      wrote = true;
    }
    // Dependencies change one code at a time, so a cycle or an unknown code is named.
    const wanted = list(deps);
    const changes = [
      ...wanted.filter((code) => !current.depends_on_codes.includes(code)).map((code) => ({ code, remove: false })),
      ...current.depends_on_codes.filter((code) => !wanted.includes(code)).map((code) => ({ code, remove: true })),
    ];
    for (const change of changes) {
      const refused = await store.editCardDependency(session.id, current.id, change.code, change.remove);
      if (refused !== null) {
        setError(wrote ? `${refused} ${tr('cardEdit.othersSaved')}` : refused);
        return false;
      }
      wrote = true;
    }
    return true;
  };

  const submit = async (event: FormEvent<HTMLFormElement>): Promise<void> => {
    event.preventDefault();
    if (title.trim().length === 0 || busy) return;
    setBusy(true);
    setError(null);
    const saved = card === null ? await create() : await edit(card);
    setBusy(false);
    if (saved) {
      onClose();
      return;
    }
    const store = useSessionStore.getState();
    setError((prev) => prev ?? (store.ownerRouteRefusal === null ? store.errorMessage : null));
  };

  const close = (): void => {
    useSessionStore.getState().clearError();
    onClose();
  };

  return (
    <Dialog open onOpenChange={(open) => { if (!open) close(); }}>
      <DialogContent testId="card-edit-dialog">
        <form onSubmit={(e) => { void submit(e); }} className="flex min-h-0 flex-col">
          <DialogHeader>
            <DialogTitle>{card === null ? tr('cardEdit.newCard') : tr('cardEdit.edit', { code: card.code })}</DialogTitle>
          </DialogHeader>
          <div className="grid grid-cols-2 gap-3 overflow-y-auto px-5 py-4">
            <div className="col-span-2">
              <Row label={tr('cardEdit.title')}>
                <input {...part('field')} required autoFocus value={title} onChange={(e) => { setTitle(e.target.value); }} placeholder={tr('cardEdit.titlePlaceholder')} className={FIELD_CLASS} />
              </Row>
            </div>
            <div className="col-span-2">
              <Row label={tr('glossary.brief.label')}>
                <textarea {...part('field')} rows={3} value={brief} onChange={(e) => { setBrief(e.target.value); }} placeholder={tr('cardEdit.briefPlaceholder')} className={`${FIELD_CLASS} min-h-16 py-1.5`} />
              </Row>
            </div>
            <div className="col-span-2">
              <Row label={tr('cardEdit.acceptance')}>
                <textarea {...part('field')} rows={3} data-testid="board-add-card-ac" value={criteria} onChange={(e) => { setCriteria(e.target.value); }} className={`${FIELD_CLASS} min-h-16 py-1.5`} />
              </Row>
            </div>
            <Row label={tr('cardEdit.tags')}>
              <input {...part('field')} value={tags} onChange={(e) => { setTags(e.target.value); }} placeholder={tr('cardEdit.commaSeparated')} className={FIELD_CLASS} />
            </Row>
            <Row label={tr('cardEdit.waitsFor')}>
              <input {...part('field')} data-testid="board-add-card-deps" value={deps} onChange={(e) => { setDeps(e.target.value); }} placeholder="C-1, C-2" className={`${FIELD_CLASS} tabular-nums`} />
            </Row>
            <Row label={tr('cardEdit.group')}>
              <input {...part('field')} value={group} onChange={(e) => { setGroup(e.target.value); }} className={FIELD_CLASS} />
            </Row>
            {folders.length > 0 ? (
              <Row label={tr('dashboard.folder')}>
                <select {...part('field')} data-testid="board-add-card-folder" value={folder} onChange={(e) => { setFolder(e.target.value); setOwner(''); }} className={FIELD_CLASS}>
                  <option value="">{tr('cardEdit.defaultFolder')}</option>
                  {folders.map((f) => <option key={f.id} value={f.id}>{f.label}</option>)}
                </select>
              </Row>
            ) : null}
            {card === null ? (
              <Row label={tr('plan.owner')}>
                <select {...part('field')} data-testid="board-add-card-owner" value={owner} onChange={(e) => { setOwner(e.target.value); }} className={FIELD_CLASS}>
                  <option value="">{tr('plan.anyOwner')}</option>
                  {ownersChecked
                    ? routes.map((r, i) => <option key={`${r.node_id}-${r.tag ?? ''}`} value={String(i)}>{ownerLabel(r)}</option>)
                    : agents.map((a) => <option key={a.id} value={a.name}>{a.name}</option>)}
                </select>
              </Row>
            ) : null}
            {card === null && ownersChecked && routes.length === 0 ? <p data-testid="board-add-card-no-owner" className="col-span-2 text-2xs text-muted-foreground">No agent can take cards in this folder.</p> : null}
            {ownerRefusal !== null ? <p role="alert" data-testid="board-add-card-owner-error" className="col-span-2 text-2xs text-status-error">{ownerRefusal}</p> : null}
            {error !== null ? <p role="alert" data-testid="card-edit-error" className="col-span-2 text-xs text-status-error">{error}</p> : null}
          </div>
          <DialogFooter>
            <Button variant="ghost" onClick={close}>{tr('ui.common.cancel')}</Button>
            <Button type="submit" variant="primary" disabled={busy} testId="card-edit-save">{tr(card === null ? 'ui.folder.create' : 'plans.save')}</Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  );
}
