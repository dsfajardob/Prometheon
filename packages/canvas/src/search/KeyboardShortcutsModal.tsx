import type { ReactElement } from 'react';
import { Dialog, DialogContent, DialogHeader, DialogTitle } from '@prometheon/ui';

/** The modifier key's name where the app runs: ⌘ on a Mac, Ctrl elsewhere. */
export function modifierKeyLabel(): string {
  const platform = typeof navigator === 'undefined' ? '' : navigator.userAgent;
  return /Mac|iPhone|iPad/.test(platform) ? '⌘' : 'Ctrl';
}

interface ShortcutGroup {
  readonly title: string;
  readonly rows: readonly (readonly [keys: string, does: string])[];
}

/** Every shortcut the app answers, by where it works (each one is handled by that screen). */
export function shortcutGroups(mod: string): readonly ShortcutGroup[] {
  return [
    { title: 'Everywhere', rows: [[`${mod} K`, 'Search and jump to anything'], ['?', 'Show these shortcuts'], ['Esc', 'Close a dialog or a drawer']] },
    { title: 'Moving around', rows: [['Tab', 'Move to the next control or result'], ['Enter', 'Choose the focused result']] },
    { title: 'In a session', rows: [['J  ↓', 'Next card waiting for review'], ['K  ↑', 'Previous card waiting for review'], ['Enter', 'Open the chosen card’s changes']] },
    {
      title: 'On a flow canvas',
      rows: [
        ['/', 'Add a node'], ['F', 'Fit the flow to the screen'], [`${mod} D`, 'Duplicate the selected node'],
        [`${mod} Z`, 'Undo'], [`${mod} ⇧ Z`, 'Redo'], [`${mod} S`, 'Save the flow'],
        ['Delete', 'Remove the selection'], ['Esc', 'Clear the selection'],
      ],
    },
  ];
}

export interface KeyboardShortcutsModalProps {
  readonly open: boolean;
  readonly onOpenChange: (open: boolean) => void;
}

/** `?`: the keyboard shortcuts, grouped by where they work. */
export function KeyboardShortcutsModal(props: KeyboardShortcutsModalProps): ReactElement {
  const groups = shortcutGroups(modifierKeyLabel());
  return (
    <Dialog open={props.open} onOpenChange={props.onOpenChange}>
      <DialogContent ariaLabel="Keyboard shortcuts" testId="keyboard-shortcuts-modal" className="max-w-lg">
        <DialogHeader>
          <DialogTitle>Keyboard shortcuts</DialogTitle>
        </DialogHeader>
        <div className="grid grid-cols-2 gap-x-6 gap-y-4">
          {groups.map((group) => (
            <section key={group.title} aria-label={group.title} className="flex flex-col gap-1">
              <h3 className="text-xs font-semibold text-muted-foreground">{group.title}</h3>
              <dl className="flex flex-col gap-1">
                {group.rows.map(([keys, does]) => (
                  <div key={`${keys}-${does}`} className="flex items-baseline justify-between gap-3 text-xs">
                    <dt className="text-foreground">{does}</dt>
                    <dd><kbd className="rounded border border-border bg-muted px-1.5 py-0.5 font-mono text-[10px] text-muted-foreground">{keys}</kbd></dd>
                  </div>
                ))}
              </dl>
            </section>
          ))}
        </div>
      </DialogContent>
    </Dialog>
  );
}
