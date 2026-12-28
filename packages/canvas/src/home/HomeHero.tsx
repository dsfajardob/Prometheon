import { useId, useMemo } from 'react';
import type { ReactElement } from 'react';
import type { Session } from '@prometheon/contracts';
import { useAttentionStore } from '@prometheon/domain';
import { Annotation, SlotArt, cn, part, useI18n, useThemeSlot } from '@prometheon/ui';
import { buildHeroCopy, countHeroSessions } from './heroWords';

export interface HomeHeroProps {
  readonly sessions: readonly Session[];
}

/** Home state hero (`home.layout: hero`): count or sentence state lines with optional `hero.home` art. */
export function HomeHero(props: HomeHeroProps): ReactElement {
  const { sessions } = props;
  const { locale } = useI18n();
  const valueId = useId();
  const voice = useThemeSlot('voice.hero');
  const heroArt = useThemeSlot('hero.art');
  const attentionItems = useAttentionStore((state) => state.items);

  const counts = useMemo(() => countHeroSessions(sessions, attentionItems), [sessions, attentionItems]);
  const copy = useMemo(() => buildHeroCopy(counts, voice, locale), [counts, voice, locale]);
  const isSprite = heroArt === 'sprite';
  const isPicture = heroArt === 'picture';

  return (
    <section
      {...part('hero')}
      data-testid="home-hero"
      data-voice={voice}
      data-hero-art={heroArt}
      aria-labelledby={valueId}
      className={cn(
        'relative flex flex-wrap items-center justify-between gap-6 rounded-xl border border-border bg-card px-6 py-6 shadow-card',
        isSprite ? 'flex-col items-stretch' : undefined,
      )}
    >
      {isSprite ? (
        <SlotArt slot="hero.home" height={120} testId="home-hero-art" className="w-full shrink-0 overflow-hidden" />
      ) : null}

      <div className="min-w-0 flex-1 space-y-2">
        <div className="flex flex-wrap items-baseline gap-x-3 gap-y-1">
          <p
            id={valueId}
            {...part('hero-value')}
            data-testid="home-hero-value"
            className="font-display text-display-2 font-semibold leading-tight tracking-tight text-card-foreground text-balance"
          >
            {copy.firstSegments.map((segment, index) => {
              if (segment.kind === 'numeral') {
                return (
                  <span key={index} {...part('hero-numeral', { status: copy.firstStatus })} data-testid="home-hero-numeral" className="tabular-nums">
                    {segment.text}
                  </span>
                );
              }
              if (segment.kind === 'word') {
                return (
                  <span key={index} {...part('hero-word', { status: copy.firstStatus })} data-testid="home-hero-word">
                    {segment.text}
                  </span>
                );
              }
              return <span key={index}>{segment.text}</span>;
            })}
          </p>
          <Annotation
            anchor="home.live"
            count={counts.running}
            arrow="left"
            repeatsVisibleText
            testId="annotation-home-live"
          />
        </div>

        <p
          {...part('hero-line', { status: copy.secondStatus })}
          data-testid="home-hero-line"
          className={cn(
            'text-heading-3 text-balance',
            copy.secondStatus === 'blocked'
              ? 'font-medium text-status-warning'
              : copy.secondStatus === 'failed'
                ? 'font-medium text-status-error'
                : 'text-muted-foreground',
          )}
        >
          {copy.secondText}
        </p>
      </div>

      {isPicture ? (
        <SlotArt slot="hero.home" testId="home-hero-art" className="max-h-40 max-w-56 shrink-0 object-contain" />
      ) : null}
    </section>
  );
}
