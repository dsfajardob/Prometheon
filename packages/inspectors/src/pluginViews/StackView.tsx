import { useState } from 'react';
import type { ComponentType, ReactElement } from 'react';
import type { PluginViewData, PluginViewSection } from '@prometheon/contracts';
import { Badge, Icon, cn, formatNumber, part, useI18n } from '@prometheon/ui';
import { CallBar, InlineSlot } from './viewParts';

type StackData = Extract<PluginViewData, { kind: 'stack' }>;

const MAX_STACK_SECTIONS = 100;

/** How a stack draws the view of each of its sections (the renderer's own body). */
export type PluginViewBodyComponent = ComponentType<{ readonly data: PluginViewData; readonly place: string }>;

function Section(props: { readonly section: PluginViewSection; readonly place: string; readonly index: number; readonly Body: PluginViewBodyComponent }): ReactElement {
  const { section, place, Body } = props;
  const { t } = useI18n();
  const [open, setOpen] = useState(section.collapsed !== true);
  const title = section.title ?? null;
  const heading = title ?? t('pluginView.stack.section', { n: props.index + 1 });
  const hasHead = title !== null || section.badge != null || (section.actions ?? []).length > 0 || section.collapsed === true;
  return (
    <section className="space-y-2" data-testid={`plugin-stack-section-${place}`}>
      {hasHead ? (
        <div className="flex items-center justify-between gap-2">
          <div className="flex min-w-0 items-center gap-2">
            {section.collapsed === true ? (
              <h3 className="min-w-0">
                <button
                  {...part('button', { variant: 'ghost', size: 'sm', state: { open } })}
                  type="button" aria-expanded={open} data-testid={`plugin-stack-toggle-${place}`} onClick={(): void => { setOpen((o) => !o); }}
                  className="inline-flex cursor-pointer items-center gap-1 rounded-sm text-sm font-medium text-foreground transition-colors hover:text-foreground/80 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50"
                >
                  <Icon name="chevron-right" aria-hidden="true" className={cn('size-3.5 text-muted-foreground transition-transform', open && 'rotate-90')} />
                  <span className="break-words text-left">{heading}</span>
                </button>
              </h3>
            ) : title !== null ? (
              <h3 className="min-w-0 break-words text-sm font-medium text-foreground">{title}</h3>
            ) : null}
            {section.badge != null ? <Badge tone={section.badge.tone ?? 'neutral'}>{section.badge.label}</Badge> : null}
          </div>
          <CallBar calls={section.actions} place={place} title={heading} />
        </div>
      ) : null}
      {section.description != null ? <p className="text-xs text-muted-foreground">{section.description}</p> : null}
      {/* The view has its own place: a form in it draws its own answers, the section's buttons theirs. */}
      {open ? <Body data={section.view} place={`${place}/view`} /> : null}
      <InlineSlot places={[place]} />
    </section>
  );
}

/** Views under one another, each with its own heading and buttons; a folded one opens on demand. */
export function StackView(props: { readonly data: StackData; readonly place: string; readonly Body: PluginViewBodyComponent }): ReactElement {
  const { locale, t } = useI18n();
  const shown = props.data.sections.slice(0, MAX_STACK_SECTIONS);
  return (
    <div className="space-y-6" data-testid="plugin-view-stack">
      {shown.map((section, i) => (
        <Section key={i} section={section} index={i} place={`${props.place}/s${String(i)}`} Body={props.Body} />
      ))}
      {props.data.sections.length > MAX_STACK_SECTIONS ? (
        <p className="text-xs text-muted-foreground tabular-nums">
          {t('pluginView.showing', { shown: formatNumber(MAX_STACK_SECTIONS, locale), total: formatNumber(props.data.sections.length, locale) })}
        </p>
      ) : null}
    </div>
  );
}
