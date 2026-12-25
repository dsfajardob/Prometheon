import { useEffect, useState } from 'react';
import type { ReactElement } from 'react';
import type { SessionId, ShareableReportPart, ShareableReportPreview, ShareableReportRequest } from '@prometheon/contracts';
import { Button, Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from '@prometheon/ui';
import { formatByteSize } from './sessionFormatters';

const PART_LABELS: Readonly<Record<ShareableReportPart, string>> = {
  summary: 'Summary',
  documents: 'Documents',
  diffs: 'Changes',
  timeline: 'Timeline',
  replay: 'Replay',
  screenshots: 'Screenshots',
};

export interface ShareableReportModalProps {
  readonly open: boolean;
  readonly sessionId: SessionId;
  readonly preview: (sessionId: SessionId) => Promise<ShareableReportPreview>;
  readonly write: (sessionId: SessionId, request: ShareableReportRequest) => Promise<Blob>;
  readonly onClose: () => void;
  readonly onSaved: (filename: string) => void;
}

/**
 * Chooses the parts of a one-file report anyone can open offline: the daemon lists what each
 * part holds, writes the file into the workspace without the parts left out, and the browser
 * downloads it.
 */
export function ShareableReportModal(props: ShareableReportModalProps): ReactElement {
  const { open, sessionId, preview, write, onClose, onSaved } = props;
  const [loaded, setLoaded] = useState<{ readonly sessionId: SessionId; readonly preview: ShareableReportPreview } | null>(null);
  const [excluded, setExcluded] = useState<ReadonlySet<ShareableReportPart>>(new Set());
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    if (!open) return undefined;
    let live = true;
    preview(sessionId).then(
      (answer) => { if (live) setLoaded({ sessionId, preview: answer }); },
      () => { if (live) setError('What the report can hold could not be read.'); },
    );
    return (): void => { live = false; };
  }, [open, preview, sessionId]);

  const sections = loaded?.sessionId === sessionId ? loaded.preview.sections : [];
  const kept = sections.filter((s) => !excluded.has(s.part));
  const toggle = (part: ShareableReportPart, on: boolean): void => {
    setExcluded((prev) => {
      const next = new Set(prev);
      if (on) next.delete(part); else next.add(part);
      return next;
    });
  };
  const download = (): void => {
    setBusy(true);
    setError(null);
    const filename = `report-${sessionId}.html`;
    write(sessionId, { exclude: [...excluded] })
      .then((blob) => {
        if (typeof URL.createObjectURL === 'function') {
          const url = URL.createObjectURL(blob);
          const anchor = document.createElement('a');
          anchor.href = url;
          anchor.download = filename;
          anchor.click();
          URL.revokeObjectURL(url);
        }
        onSaved(filename);
      }, () => { setError('The report could not be made.'); })
      .finally(() => { setBusy(false); });
  };

  return (
    <Dialog open={open} onOpenChange={(next): void => { if (!next && !busy) onClose(); }}>
      <DialogContent testId="shareable-report-modal" showCloseButton={!busy}>
        <DialogHeader>
          <DialogTitle>Shareable report</DialogTitle>
          <DialogDescription>
            One HTML file that opens without a network. Home folders, environment values and keys are removed, and web addresses cannot be clicked.
          </DialogDescription>
        </DialogHeader>
        {sections.length === 0 && error === null ? <p className="text-xs text-muted-foreground">Reading what the report can hold…</p> : null}
        <ul className="space-y-1">
          {sections.map((s) => (
            <li key={s.part}>
              <label className="flex items-center gap-2 text-xs text-foreground">
                <input type="checkbox" data-testid={`shareable-report-part-${s.part}`} checked={!excluded.has(s.part)} disabled={busy} onChange={(e): void => { toggle(s.part, e.currentTarget.checked); }} className="size-4 accent-primary" />
                <span className="flex-1">{PART_LABELS[s.part]}</span>
                <span className="tabular-nums text-muted-foreground">{`${String(s.items)} · ${formatByteSize(s.bytes)}`}</span>
              </label>
            </li>
          ))}
        </ul>
        {error !== null ? <p role="alert" data-testid="shareable-report-error" className="text-xs text-status-error">{error}</p> : null}
        <DialogFooter>
          <Button variant="ghost" testId="shareable-report-cancel" disabled={busy} onClick={onClose}>Cancel</Button>
          <Button testId="shareable-report-download" disabled={busy || kept.length === 0} onClick={download}>Download report</Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
