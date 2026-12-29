import type { ReactElement } from 'react';
import { THEME_PART_TONES } from '@prometheon/contracts';
import {
  Card, CardContent, CardDescription, CardFooter, CardHeader, CardTitle,
  Empty, EmptyDescription, EmptyHeader, EmptyTitle, PageContainer, PageHeader,
  Panel, ResizableHandle, SectionHeading, Separator, Skeleton, StatTile, part, useI18n,
} from '@prometheon/ui';
import type { SpecimenEntry } from '../specimenContext';

function SurfacesSpecimen(): ReactElement {
  const { t } = useI18n();
  const heading = t('themes.specimen.heading');
  const body = t('themes.specimen.body');

  return (
    <div className="flex flex-col gap-3">
      <PageContainer className="gap-3 rounded-lg border border-border bg-background px-3 py-3">
        <PageHeader title={heading} description={body} level={2} />
        <SectionHeading title={heading} count={3} />
      </PageContainer>
      <div className="grid grid-cols-2 gap-2">
        <Card state="first">
          <CardHeader className="pt-3">
            <CardTitle>{heading}</CardTitle>
            <CardDescription>{body}</CardDescription>
          </CardHeader>
          <CardContent className="py-2 text-xs text-muted-foreground">card</CardContent>
          <CardFooter className="pb-3 text-2xs text-muted-foreground">first</CardFooter>
        </Card>
        <Card state="selected">
          <CardHeader className="pt-3">
            <CardTitle>{heading}</CardTitle>
            <CardDescription>selected</CardDescription>
          </CardHeader>
          <CardContent className="py-2">
            <div {...part('well')} className="rounded-md border border-border bg-muted px-2.5 py-1.5 text-2xs text-muted-foreground">well</div>
          </CardContent>
        </Card>
      </div>
      <Panel title={heading}>
        <p className="text-xs text-muted-foreground">{body}</p>
      </Panel>
      <div className="grid grid-cols-3 gap-2">
        {THEME_PART_TONES.stat.map((tone, i) => (
          <StatTile
            key={tone}
            label={tone}
            value={String((i + 1) * 12)}
            tone={tone}
            {...(i === 0 ? { state: 'first' } : i === THEME_PART_TONES.stat.length - 1 ? { state: 'last' } : {})}
          />
        ))}
      </div>
      <div className="flex items-center gap-3">
        <div className="flex-1"><Separator orientation="horizontal" /></div>
        <div className="h-5"><Separator orientation="vertical" /></div>
        <div {...part('separator', { tone: 'danger' })} role="separator" className="h-px flex-1 bg-destructive" />
        <ResizableHandle orientation="vertical" className="h-5" />
        <ResizableHandle orientation="horizontal" className="w-8" />
      </div>
      <div className="flex items-center gap-2">
        <Skeleton className="h-4 w-24" />
        <Skeleton className="h-4 flex-1" />
      </div>
      <Empty className="py-4">
        <EmptyHeader>
          <EmptyTitle>{heading}</EmptyTitle>
          <EmptyDescription>{body}</EmptyDescription>
        </EmptyHeader>
      </Empty>
    </div>
  );
}

export const specimenEntry: SpecimenEntry = {
  id: 'surfaces',
  title: 'Surfaces & layout',
  order: 20,
  parts: [
    'page', 'page-header', 'page-title', 'section-heading', 'card', 'card-header',
    'panel', 'well', 'separator', 'skeleton', 'empty', 'resize-handle', 'stat', 'stat-value',
  ],
  render: (): ReactElement => <SurfacesSpecimen />,
};
