import type { ReactElement } from 'react';
import { THEME_PART_TONES, THEME_PART_VARIANTS } from '@prometheon/contracts';
import {
  Command, CommandGroup, CommandInput, CommandItem, CommandSeparator, CommandShortcut,
  Tabs, TabsContent, TabsList, TabsTrigger, part, useI18n,
} from '@prometheon/ui';
import type { SpecimenEntry } from '../specimenContext';

const noop = (): void => undefined;

function OverlaysSpecimen(): ReactElement {
  const { t } = useI18n();
  const heading = t('themes.specimen.heading');
  const body = t('themes.specimen.body');

  return (
    <div className="flex flex-col gap-3">
      <Tabs defaultValue="a">
        <TabsList>
          <TabsTrigger value="a">{t('themes.specimen.item', { n: 1 })}</TabsTrigger>
          <TabsTrigger value="b">{t('themes.specimen.item', { n: 2 })}</TabsTrigger>
          <TabsTrigger value="c" disabled>{t('themes.specimen.item', { n: 3 })}</TabsTrigger>
        </TabsList>
        <TabsContent value="a" className="text-xs text-muted-foreground">{body}</TabsContent>
        <TabsContent value="b" className="text-xs text-muted-foreground">{heading}</TabsContent>
      </Tabs>
      <div className="grid grid-cols-2 gap-2">
        <div {...part('popover', { state: 'open' })} className="rounded-lg border border-border bg-popover p-2 text-xs text-popover-foreground shadow-pop">
          <div className="font-medium">popover</div>
          <div className="text-2xs text-muted-foreground">{t('themes.specimen.note')}</div>
        </div>
        <div {...part('menu', { state: 'open' })} className="flex flex-col gap-0.5 rounded-lg border border-border bg-popover p-1 text-xs text-popover-foreground shadow-pop">
          <div {...part('menu-label')} className="px-2 py-1 text-2xs font-semibold text-muted-foreground">menu</div>
          <div {...part('menu-item', { tone: 'neutral' })} className="rounded-sm px-2 py-1">{t('themes.specimen.action')}</div>
          <div {...part('menu-item', { tone: 'danger' })} className="rounded-sm px-2 py-1 text-destructive">danger</div>
        </div>
      </div>
      <Command className="border border-border shadow-card">
        <CommandInput autoFocus={false} placeholder={t('themes.specimen.placeholder')} />
        <CommandGroup heading={heading}>
          <CommandItem onSelect={noop}>
            <span>{t('themes.specimen.item', { n: 1 })}</span>
            <CommandShortcut>⌘1</CommandShortcut>
          </CommandItem>
          <CommandSeparator />
          <CommandItem onSelect={noop} disabled>
            <span>{t('themes.specimen.item', { n: 2 })}</span>
            <CommandShortcut>⌘2</CommandShortcut>
          </CommandItem>
        </CommandGroup>
      </Command>
      <div {...part('scrim')} className="rounded-lg bg-scrim p-3">
        <div {...part('dialog', { state: 'open' })} className="overflow-hidden rounded-xl border border-border bg-popover text-popover-foreground shadow-pop">
          <div {...part('dialog-header')} className="border-b border-border px-3 py-2 text-xs font-semibold">{heading}</div>
          <div className="px-3 py-2 text-2xs text-muted-foreground">{body}</div>
        </div>
      </div>
      <div className="grid grid-cols-2 gap-2">
        {THEME_PART_VARIANTS.drawer.map((variant) => (
          <div key={variant} {...part('drawer', { variant, state: 'open' })} className="rounded-lg border border-border bg-card px-3 py-2 text-xs text-card-foreground shadow-raised">
            drawer · {variant}
          </div>
        ))}
      </div>
      <div className="flex flex-wrap items-center gap-2">
        <span {...part('tooltip')} className="inline-flex rounded-md border border-border bg-popover px-2 py-1 text-2xs text-popover-foreground shadow-pop">
          {t('themes.specimen.note')}
        </span>
        {THEME_PART_TONES.toast.map((tone) => (
          <div key={tone} {...part('toast', { tone })} className="inline-flex items-center gap-1.5 rounded-lg border border-border bg-popover px-2.5 py-1.5 text-2xs text-popover-foreground shadow-pop">
            <span>{tone}</span>
          </div>
        ))}
      </div>
    </div>
  );
}

export const specimenEntry: SpecimenEntry = {
  id: 'overlays',
  title: 'Tabs & overlays',
  order: 40,
  parts: [
    'tabs', 'tab', 'popover', 'menu', 'menu-item', 'menu-label', 'command',
    'command-input', 'dialog', 'dialog-header', 'drawer', 'tooltip', 'toast', 'scrim',
  ],
  render: (): ReactElement => <OverlaysSpecimen />,
};
