import { useEffect, useRef, useState } from 'react';
import type { FormEvent, KeyboardEvent, ReactElement, ReactNode } from 'react';
import type { AgentProfile, CreateSessionCardRequest, LinkedFolder, Session, SessionCard, SessionId, UpdateSessionCardRequest } from '@prometheon/contracts';
import { ownerRoutesKey, useAppSettingsStore, useSessionStore } from '@prometheon/domain';
import { Button, Dialog, DialogContent, DialogTitle, Switch, getLocale, part, toast, translate, useI18n } from '@prometheon/ui';
import type { MessageKey, MessageParams } from '@prometheon/ui';
import { modifierKeyLabel } from '../search/appShortcuts';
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

/** What a new card's composer holds as typed text. */
interface CardDraft {
  readonly title: string;
  readonly brief: string;
  readonly criteria: string;
  readonly tags: string;
  readonly deps: string;
  readonly group: string;
}
const EMPTY_DRAFT: CardDraft = { title: '', brief: '', criteria: '', tags: '', deps: '', group: '' };

// A new card typed but not sent, per session, for the app's run: it comes back when the composer
// opens again. Closing with text keeps it; a card created from it clears it.
const draftsBySession = new Map<SessionId, CardDraft>();
// "Create more" stays as the person left it for the app's run.
let createMoreOn = false;

/** The user's display name when one is set, else You. Recorded in the session only, never passed to Git. */
function recordedName(): string {
  const name = useAppSettingsStore.getState().settings.profile?.display_name?.trim() ?? '';
  return name.length > 0 ? name : 'You';
}

const list = (text: string): string[] => text.split(',').map((t) => t.trim()).filter((t) => t.length > 0);

/** Rows of a text area that grows with what is typed, between `min` and `max`. */
const rowsFor = (text: string, min: number, max: number): number => Math.min(max, Math.max(min, text.split('\n').length));

const PILL_INPUT_CLASS = 'h-6 min-w-0 rounded-sm bg-secondary px-2 text-xs text-foreground transition-colors placeholder:text-muted-foreground hover:bg-accent focus:ring-2 focus:ring-ring/40 focus:outline-none';
// Borderless in the built-in look; the padding, pulled back by the margin, keeps the text off the
// frame a theme pack may give every field, while the text still lines up with the captions.
const BARE_TEXT_CLASS = '-mx-2 w-[calc(100%+1rem)] resize-none rounded-md bg-transparent px-2 py-1 text-foreground placeholder:text-muted-foreground focus:outline-none';

/** One property of the card: a quiet word, then its value as a pill. */
function Pill(props: { readonly label: string; readonly children: ReactNode }): ReactElement {
  return (
    <label className="inline-flex min-w-0 items-center gap-1.5 text-xs text-muted-foreground">
      <span className="shrink-0">{props.label}</span>
      {props.children}
    </label>
  );
}

/**
 * The card composer: creates a Backlog card, or edits one the run does not hold. A title, what
 * the card asks, its acceptance criteria, then its properties as pills. "Create more" keeps the
 * composer open for the next card; `Mod Enter` saves. Every refusal of the daemon is shown here in
 * its own words (a held card, a cycle, a missing owner route).
 */
export function CardEditDialog(props: CardEditDialogProps): ReactElement {
  const { session, agents, card, folders, onClose } = props;
  useI18n();
  const creating = card === null;
  const [draft] = useState<CardDraft>(() => (creating ? (draftsBySession.get(session.id) ?? EMPTY_DRAFT) : EMPTY_DRAFT));
  const [title, setTitle] = useState(card?.title ?? draft.title);
  const [brief, setBrief] = useState(card?.brief ?? draft.brief);
  const [criteria, setCriteria] = useState(card?.acceptance_criteria ?? draft.criteria);
  const [tags, setTags] = useState(card === null ? draft.tags : card.tags.join(', '));
  const [deps, setDeps] = useState(card === null ? draft.deps : card.depends_on_codes.join(', '));
  const [group, setGroup] = useState(card?.group_name ?? draft.group);
  // '' lets the daemon pick the folder.
  const [folder, setFolder] = useState(card?.folder_id ?? '');
  // A new card's owner: a route, by its place in that folder's routes, when owners are checked;
  // else an agent of the session, by name. An edit leaves the owner to the Plan.
  const [owner, setOwner] = useState('');
  const [more, setMore] = useState<boolean>(createMoreOn);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const titleRef = useRef<HTMLInputElement>(null);
  const routes = useSessionStore((state) => state.ownerRoutes[ownerRoutesKey(session.id, folder || null)]) ?? [];
  const ownersChecked = useSessionStore((state) => state.ownersChecked[session.id] === true);
  const ownerRefusal = useSessionStore((state) => state.ownerRouteRefusal);
  useEffect(() => {
    if (card === null) void useSessionStore.getState().loadOwnerRoutes(session.id, folder || null);
  }, [card, session.id, folder]);

  /** Sends the new card; the code of the card the daemon made, or null on a refusal. */
  const create = async (): Promise<string | null> => {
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
    const store = useSessionStore.getState();
    const before = new Set((store.sessions.find((s) => s.id === session.id)?.cards ?? session.cards).map((c) => c.id));
    const updated = await store.addCard(session.id, req);
    if (updated === null) return null;
    return updated.cards.find((c) => !before.has(c.id))?.code ?? req.title;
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

  /** A card was added while "Create more" is on: the texts go, the pills stay, the title takes the focus. */
  const readyForNext = (code: string): void => {
    setTitle('');
    setBrief('');
    setCriteria('');
    toast.success(tr('cardEdit.created', { code, backlog: tr('board.column.backlog') }));
    titleRef.current?.focus();
  };

  const save = async (): Promise<void> => {
    if (title.trim().length === 0 || busy) return;
    setBusy(true);
    setError(null);
    let saved: boolean;
    if (card === null) {
      const code = await create();
      saved = code !== null;
      if (code !== null) {
        draftsBySession.delete(session.id);
        if (more) {
          setBusy(false);
          readyForNext(code);
          return;
        }
      }
    } else {
      saved = await edit(card);
    }
    setBusy(false);
    if (saved) {
      onClose();
      return;
    }
    const store = useSessionStore.getState();
    setError((prev) => prev ?? (store.ownerRouteRefusal === null ? store.errorMessage : null));
  };

  const submit = (event: FormEvent<HTMLFormElement>): void => {
    event.preventDefault();
    void save();
  };

  const onFormKey = (event: KeyboardEvent<HTMLFormElement>): void => {
    if (event.key === 'Enter' && (event.metaKey || event.ctrlKey)) {
      event.preventDefault();
      void save();
    }
  };

  const close = (): void => {
    // A new card's typed text is kept for the next time the composer opens.
    if (card === null) {
      const typed = title.trim() !== '' || brief.trim() !== '' || criteria.trim() !== '';
      if (typed) draftsBySession.set(session.id, { title, brief, criteria, tags, deps, group });
      else draftsBySession.delete(session.id);
    }
    useSessionStore.getState().clearError();
    onClose();
  };

  const mod = modifierKeyLabel();
  return (
    <Dialog open onOpenChange={(open) => { if (!open) close(); }}>
      <DialogContent testId="card-edit-dialog" className="max-w-[40rem]">
        <form onSubmit={submit} onKeyDown={onFormKey} className="flex min-h-0 flex-col">
          <div className="flex min-h-0 flex-col gap-3 overflow-y-auto px-5 pt-4 pb-2">
            <DialogTitle className="pr-8 text-xs font-medium text-muted-foreground">
              {card === null ? tr('cardEdit.newCard') : tr('cardEdit.edit', { code: card.code })}
            </DialogTitle>
            <input
              {...part('field', { size: 'md' })}
              ref={titleRef}
              required
              autoFocus
              aria-label={tr('cardEdit.title')}
              data-testid="card-edit-title"
              value={title}
              onChange={(e) => { setTitle(e.target.value); }}
              placeholder={tr('cardEdit.titlePlaceholder')}
              className={`${BARE_TEXT_CLASS} text-heading-3 font-medium`}
            />
            <textarea
              {...part('field', { size: 'md' })}
              aria-label={tr('glossary.brief.label')}
              data-testid="card-edit-brief"
              rows={rowsFor(brief, 3, 10)}
              value={brief}
              onChange={(e) => { setBrief(e.target.value); }}
              placeholder={tr('cardEdit.briefPlaceholder')}
              className={`${BARE_TEXT_CLASS} text-sm leading-5`}
            />
            <label className="flex flex-col gap-1">
              <span className="text-xs text-muted-foreground">{tr('cardEdit.acceptance')}</span>
              <textarea
                {...part('field', { size: 'md' })}
                data-testid="board-add-card-ac"
                rows={rowsFor(criteria, 2, 10)}
                value={criteria}
                onChange={(e) => { setCriteria(e.target.value); }}
                className={`${BARE_TEXT_CLASS} text-sm leading-5`}
              />
            </label>
            <div data-testid="card-edit-properties" className="flex flex-wrap items-center gap-1.5 pt-1">
              {card === null ? (
                <Pill label={tr('plan.owner')}>
                  <select {...part('field', { size: 'xs' })} data-testid="board-add-card-owner" value={owner} onChange={(e) => { setOwner(e.target.value); }} className={`${PILL_INPUT_CLASS} max-w-40 cursor-pointer`}>
                    <option value="">{tr('plan.anyOwner')}</option>
                    {ownersChecked
                      ? routes.map((r, i) => <option key={`${r.node_id}-${r.tag ?? ''}`} value={String(i)}>{ownerLabel(r)}</option>)
                      : agents.map((a) => <option key={a.id} value={a.name}>{a.name}</option>)}
                  </select>
                </Pill>
              ) : null}
              {folders.length > 0 ? (
                <Pill label={tr('dashboard.folder')}>
                  <select {...part('field', { size: 'xs' })} data-testid="board-add-card-folder" value={folder} onChange={(e) => { setFolder(e.target.value); setOwner(''); }} className={`${PILL_INPUT_CLASS} max-w-40 cursor-pointer`}>
                    <option value="">{tr('cardEdit.defaultFolder')}</option>
                    {folders.map((f) => <option key={f.id} value={f.id}>{f.label}</option>)}
                  </select>
                </Pill>
              ) : null}
              <Pill label={tr('cardEdit.tags')}>
                <input {...part('field', { size: 'xs' })} data-testid="card-edit-tags" value={tags} onChange={(e) => { setTags(e.target.value); }} placeholder={tr('cardEdit.commaSeparated')} className={`${PILL_INPUT_CLASS} w-28`} />
              </Pill>
              <Pill label={tr('cardEdit.waitsFor')}>
                <input {...part('field', { size: 'xs' })} data-testid="board-add-card-deps" value={deps} onChange={(e) => { setDeps(e.target.value); }} placeholder="C-1, C-2" className={`${PILL_INPUT_CLASS} w-20 tabular-nums`} />
              </Pill>
              <Pill label={tr('cardEdit.group')}>
                <input {...part('field', { size: 'xs' })} data-testid="card-edit-group" value={group} onChange={(e) => { setGroup(e.target.value); }} className={`${PILL_INPUT_CLASS} w-24`} />
              </Pill>
            </div>
            {card === null && ownersChecked && routes.length === 0 ? <p data-testid="board-add-card-no-owner" className="text-2xs text-muted-foreground">No agent can take cards in this folder.</p> : null}
            {ownerRefusal !== null ? <p role="alert" data-testid="board-add-card-owner-error" className="text-2xs text-status-error">{ownerRefusal}</p> : null}
            {error !== null ? <p role="alert" data-testid="card-edit-error" className="text-xs text-status-error">{error}</p> : null}
          </div>
          <div className="flex items-center gap-2 px-5 pt-2 pb-4">
            {card === null ? (
              <label className="flex cursor-pointer items-center gap-2 text-xs text-muted-foreground">
                <Switch
                  testId="card-edit-create-more"
                  ariaLabel={tr('cardEdit.createMore')}
                  checked={more}
                  onCheckedChange={(on) => { createMoreOn = on; setMore(on); }}
                />
                <span aria-hidden="true">{tr('cardEdit.createMore')}</span>
              </label>
            ) : null}
            <div className="ml-auto flex items-center gap-2">
              <Button variant="ghost" onClick={close}>{tr('ui.common.cancel')}</Button>
              <Button type="submit" variant="primary" disabled={busy} testId="card-edit-save" shortcut={`${mod}↵`}>
                {tr(card === null ? 'ui.folder.create' : 'plans.save')}
              </Button>
            </div>
          </div>
        </form>
      </DialogContent>
    </Dialog>
  );
}
