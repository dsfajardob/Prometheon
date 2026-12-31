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
      className="@container/hero relative flex flex-wrap items-center justify-between gap-6 overflow-hidden rounded-xl border border-border bg-card px-6 py-6 shadow-card @max-2xl/hero:gap-4 @max-2xl/hero:px-4 @max-2xl/hero:py-4"
    >
      {/* A sprite is a full-width band above the headline in a narrow hero. In a desktop-wide hero
          (56rem and up) it sits beside the headline, which keeps at most two fifths, so the band no
          longer adds its own row and a pixel sprite still has room at its own size. */}
      {isSprite ? (
        <SlotArt
          slot="hero.home"
          height={120}
          testId="home-hero-art"
          className="shrink-0 basis-full overflow-hidden @4xl/hero:order-last @4xl/hero:min-w-0 @4xl/hero:flex-1 @4xl/hero:basis-0 @4xl/hero:[&>*]:ml-auto"
        />
      ) : null}

      <div
        className={cn(
          'min-w-0 flex-1 space-y-2',
          isSprite ? '@4xl/hero:max-w-2/5 @4xl/hero:flex-none' : undefined,
          '@max-2xl/hero:[--text-display-1:clamp(2.25rem,11cqi,4.5rem)]',
          '@max-2xl/hero:[--text-display-2:clamp(1.5rem,7cqi,3rem)]',
          '@max-2xl/hero:[--text-display-3:clamp(1.125rem,5cqi,2rem)]',
        )}
      >
        <div className="flex flex-wrap items-baseline gap-x-3 gap-y-1">
          <p
            id={valueId}
            {...part('hero-value')}
            data-testid="home-hero-value"
            className="max-w-full @max-2xl/hero:break-words font-display text-display-2 font-semibold leading-tight tracking-tight text-card-foreground text-balance"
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
            'max-w-full @max-2xl/hero:break-words text-heading-3 text-balance',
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
