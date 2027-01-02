import type { CSSProperties, ReactElement } from 'react';
import type { Value } from '@prometheon/contracts';
import { part, useI18n, useThemeRuntime } from '@prometheon/ui';
import { useSpecimenMode } from '../specimenContext';
import type { SpecimenEntry } from '../specimenContext';

function recordOf(v: Value | undefined): Readonly<Record<string, Value>> {
  return typeof v === 'object' && v !== null && !Array.isArray(v) ? v : {};
}

function colorVar(v: Value | undefined, fallback: string): string {
  return typeof v === 'string' && v.length > 0 ? v : fallback;
}

function TerminalSpecimen(): ReactElement {
  const { t } = useI18n();
  const mode = useSpecimenMode();
  const { terminal } = useThemeRuntime();
  const colorsByMode = recordOf(terminal['colors']);
  const rawMode = recordOf(colorsByMode[mode]);
  const palette = rawMode['scheme'] === 'dark' ? recordOf(colorsByMode['dark']) : rawMode;
  const ansi = Array.isArray(palette['ansi']) ? palette['ansi'] : [];
  const fontSize = typeof terminal['font_size'] === 'number' && Number.isFinite(terminal['font_size']) ? terminal['font_size'] : 12;
  const lineHeight = typeof terminal['line_height'] === 'number' && Number.isFinite(terminal['line_height']) ? terminal['line_height'] : 1.35;

  const boxStyle: CSSProperties = {
    backgroundColor: colorVar(palette['background'], 'var(--term-background)'),
    color: colorVar(palette['foreground'], 'var(--term-foreground)'),
    fontSize: `${String(fontSize)}px`,
    lineHeight: String(lineHeight),
  };

  return (
    <div {...part('terminal')} style={boxStyle} className="flex flex-col gap-2 rounded-lg border border-border p-3 font-mono">
      <div className="flex items-center gap-1.5">
        <span style={{ color: colorVar(ansi[2], 'var(--term-ansi-2)') }}>✓</span>
        <span>{t('themes.specimen.terminal')}</span>
        <span aria-hidden="true" style={{ backgroundColor: colorVar(palette['foreground'], 'var(--term-foreground)') }} className="inline-block h-3.5 w-2" />
      </div>
      <div className="grid grid-cols-8 gap-1">
        {Array.from({ length: 16 }, (_, i) => (
          <span key={i} title={`ansi-${String(i)}`} style={{ backgroundColor: colorVar(ansi[i], `var(--term-ansi-${String(i)})`) }} className="h-2.5 rounded-xs" />
        ))}
      </div>
    </div>
  );
}

export const specimenEntry: SpecimenEntry = {
  id: 'terminal',
  title: 'Terminal',
  order: 60,
  parts: ['terminal'],
  render: (): ReactElement => <TerminalSpecimen />,
};
