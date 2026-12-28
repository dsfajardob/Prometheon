/// <reference types="node" />
import { readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { cleanup, render, screen } from '@testing-library/react';
import { afterEach, describe, expect, it } from 'vitest';
import { THEME_PART_SIZES, THEME_PART_STATES, THEME_PART_TONES, THEME_PART_VARIANTS } from '@prometheon/contracts';
import { Badge } from './Badge';
import type { BadgeTone } from './Badge';
import { Button } from './Button';
import type { ButtonSize, ButtonVariant } from './Button';
import { CONTROL_HEIGHT_CLASS, CONTROL_SQUARE_CLASS, FIELD_CLASS } from './classNames';
import type { ControlHeight } from './classNames';
import { NativeSelect } from './NativeSelect';
import { PromptTextarea } from './PromptTextarea';
import {
  Field,
  FieldLabel,
  Input,
  Select,
  SelectItem,
  Textarea,
  ToggleGroup,
  ToggleGroupItem,
} from './ShadcnInputs';

const ROOT = join(dirname(fileURLToPath(import.meta.url)), '..', '..', '..');
const readJson = (path: string): unknown => JSON.parse(readFileSync(join(ROOT, path), 'utf8'));
const at = (value: unknown, ...keys: string[]): unknown =>
  keys.reduce<unknown>((v, k) => (typeof v === 'object' && v !== null ? Reflect.get(v, k) : undefined), value);

const noop = (): void => undefined;
const HEIGHTS: readonly ControlHeight[] = ['xs', 'sm', 'md'];

afterEach(() => {
  cleanup();
});

interface Facets {
  readonly part: string | null;
  readonly variant: string | null;
  readonly size: string | null;
  readonly tone: string | null;
  readonly state: string | null;
}

/** The facets an element carries, as a theme rule sees them. */
function facets(el: Element): Facets {
  return {
    part: el.getAttribute('data-part'),
    variant: el.getAttribute('data-variant'),
    size: el.getAttribute('data-size'),
    tone: el.getAttribute('data-tone'),
    state: el.getAttribute('data-state'),
  };
}

describe('the control primitives carry their parts (C3, C4)', () => {
  it('names a button by the contract variant and its size', () => {
    const variants: readonly (readonly [ButtonVariant, string])[] = [
      ['primary', 'primary'], ['default', 'primary'], ['secondary', 'secondary'], ['outline', 'outline'],
      ['danger', 'danger'], ['destructive', 'danger'], ['ghost', 'ghost'], ['link', 'link'],
    ];
    for (const [variant, named] of variants) {
      render(<Button variant={variant} testId={`b-${variant}`}>Go</Button>);
      expect(facets(screen.getByTestId(`b-${variant}`))).toEqual({ part: 'button', variant: named, size: 'md', tone: null, state: null });
    }
    const sizes: readonly ButtonSize[] = ['xs', 'sm', 'md', 'icon', 'icon-sm'];
    for (const size of sizes) {
      render(<Button size={size} testId={`s-${size}`}>Go</Button>);
      expect(screen.getByTestId(`s-${size}`).getAttribute('data-size')).toBe(size);
    }
    render(<Button testId="plain">Go</Button>);
    expect(facets(screen.getByTestId('plain'))).toMatchObject({ variant: 'secondary', size: 'md' });
  });

  it('leaves the button states to the forms the browser knows', () => {
    render(<Button disabled ariaPressed ariaBusy testId="b">Go</Button>);
    const button = screen.getByTestId('b');
    expect(button.matches('[data-part="button"]:disabled[aria-pressed="true"][aria-busy="true"]')).toBe(true);
    expect(button.hasAttribute('data-state')).toBe(false);
  });

  it('names a badge by its tone or its variant, destructive as the danger tone, rounded by radius-pill', () => {
    const tones: readonly BadgeTone[] = ['neutral', 'info', 'success', 'warning', 'danger', 'accent'];
    for (const tone of tones) {
      render(<Badge tone={tone} testId={`t-${tone}`}>Tag</Badge>);
      expect(facets(screen.getByTestId(`t-${tone}`))).toEqual({ part: 'badge', variant: null, size: null, tone, state: null });
    }
    render(<Badge testId="plain">Tag</Badge>);
    expect(screen.getByTestId('plain').getAttribute('data-tone')).toBe('neutral');
    for (const variant of ['default', 'secondary', 'outline'] as const) {
      render(<Badge variant={variant} tone="success" testId={`v-${variant}`}>Tag</Badge>);
      expect(facets(screen.getByTestId(`v-${variant}`))).toEqual({ part: 'badge', variant, size: null, tone: null, state: null });
    }
    render(<Badge variant="destructive" testId="destructive">Tag</Badge>);
    expect(facets(screen.getByTestId('destructive'))).toEqual({ part: 'badge', variant: null, size: null, tone: 'danger', state: null });
    for (const badge of document.querySelectorAll('[data-part="badge"]')) {
      expect(badge.classList.contains('rounded-pill')).toBe(true);
      expect(badge.classList.contains('rounded-sm')).toBe(false);
    }
  });

  it('makes every field box a field, its label a field-label that says disabled and invalid', () => {
    render(
      <>
        <Input testId="input" ariaInvalid />
        <Textarea testId="textarea" />
        <Select value="a" onValueChange={noop} testId="select" className="w-40">
          <SelectItem value="a">A</SelectItem>
        </Select>
        <NativeSelect id="native" label="Native" value="" onChange={noop} options={[]} error="Pick one" disabled testId="native" />
        <PromptTextarea id="prompt" label="Prompt" value="" onChange={noop} error="Write one" variables={['{{brief}}']} testId="prompt" />
        <Field invalid>
          <FieldLabel htmlFor="named">Named</FieldLabel>
        </Field>
        <FieldLabel htmlFor="alone">Alone</FieldLabel>
      </>,
    );
    expect(facets(screen.getByTestId('input'))).toMatchObject({ part: 'field', size: 'md' });
    expect(screen.getByTestId('input').getAttribute('aria-invalid')).toBe('true');
    expect(facets(screen.getByTestId('textarea'))).toMatchObject({ part: 'field', size: null });
    // The select itself is the box, not the wrapper that takes className.
    expect(facets(screen.getByTestId('select'))).toMatchObject({ part: 'field', size: 'md' });
    expect(screen.getByTestId('select').parentElement?.hasAttribute('data-part')).toBe(false);
    expect(facets(screen.getByTestId('native'))).toMatchObject({ part: 'field', size: 'md' });
    expect(facets(screen.getByTestId('prompt'))).toMatchObject({ part: 'field', size: null });

    const label = (text: string): Element => {
      const el = screen.getByText(text).closest('label');
      if (el === null) throw new Error(`no label holds ${text}`);
      return el;
    };
    expect(facets(label('Native'))).toMatchObject({ part: 'field-label', state: 'disabled invalid' });
    expect(facets(label('Prompt'))).toMatchObject({ part: 'field-label', state: 'invalid' });
    expect(facets(label('Named'))).toMatchObject({ part: 'field-label', state: 'invalid' });
    expect(facets(label('Alone'))).toMatchObject({ part: 'field-label', state: null });

    expect(facets(screen.getByRole('button', { name: '{{brief}}' }))).toMatchObject({ part: 'chip', tone: 'neutral' });
  });

  it('gives a toggle group and its items their size; pressed stays aria-pressed', () => {
    for (const size of HEIGHTS) {
      render(
        <ToggleGroup value="a" onValueChange={noop} size={size} testId={`g-${size}`}>
          <ToggleGroupItem value="a" testId={`a-${size}`}>A</ToggleGroupItem>
          <ToggleGroupItem value="b" testId={`b-${size}`}>B</ToggleGroupItem>
        </ToggleGroup>,
      );
      expect(facets(screen.getByTestId(`g-${size}`))).toMatchObject({ part: 'toggle-group', size });
      expect(facets(screen.getByTestId(`a-${size}`))).toMatchObject({ part: 'toggle-item', size, state: null });
      expect(screen.getByTestId(`a-${size}`).getAttribute('aria-pressed')).toBe('true');
      expect(screen.getByTestId(`b-${size}`).getAttribute('aria-pressed')).toBe('false');
    }
  });

  it('writes only facets the contract lists for each part', () => {
    render(
      <>
        {(['primary', 'destructive', 'link'] as const).map((v) => <Button key={v} variant={v} size="icon-sm">x</Button>)}
        <Badge variant="destructive">x</Badge>
        <Badge variant="outline">x</Badge>
        <Badge tone="accent">x</Badge>
        <NativeSelect id="n" label="N" value="" onChange={noop} options={[]} error="e" disabled />
        <ToggleGroup value="a" onValueChange={noop} size="xs"><ToggleGroupItem value="a">A</ToggleGroupItem></ToggleGroup>
        <PromptTextarea id="p" label="P" value="too long" onChange={noop} variables={['{{x}}']} warnCharThreshold={2} disabled />
      </>,
    );
    expect(document.querySelector('[data-part="alert"]')?.getAttribute('data-tone')).toBe('warning');
    const listed = (map: object, name: string): readonly string[] => {
      const values: unknown = Reflect.get(map, name);
      return Array.isArray(values) ? values.filter((v): v is string => typeof v === 'string') : [];
    };
    const tagged = [...document.querySelectorAll('[data-part]')];
    expect(tagged.length).toBeGreaterThan(8);
    for (const el of tagged) {
      const { part: name, variant, size, tone, state } = facets(el);
      if (name === null) throw new Error('a tagged element without a part');
      if (variant !== null) expect(listed(THEME_PART_VARIANTS, name)).toContain(variant);
      if (size !== null) expect(listed(THEME_PART_SIZES, name)).toContain(size);
      if (tone !== null) expect(listed(THEME_PART_TONES, name)).toContain(tone);
      for (const s of state?.split(' ') ?? []) expect(listed(THEME_PART_STATES, name)).toContain(s);
    }
  });
});

describe('control heights read the control-height tokens', () => {
  const floor = at(readJson('definitions/theme-contract.json'), 'token_groups', 'control', 'min_scaled_px');
  const shared = at(readJson('definitions/themes/base/theme.json'), 'tokens', 'shared');
  const base = at(shared, 'control');

  it('scale by --control-scale under Compact without changing at Comfortable, and never go under the contract floor', () => {
    expect(floor).toBe(18);
    // The base pack's spacing units (rem) at Comfortable and Compact -> Compact scale ratio 0.8.
    const comfortable = Number(at(shared, 'density', 'comfortable'));
    const compact = Number(at(shared, 'density', 'compact'));
    const baseRatio = compact / comfortable;
    expect([comfortable, compact, baseRatio]).toEqual([0.25, 0.2, 0.8]);
    for (const size of HEIGHTS) {
      const token = Number(at(base, `height-${size}`));
      expect(Number.isFinite(token)).toBe(true);
      for (const cls of [CONTROL_HEIGHT_CLASS[size], ...(size === 'xs' ? [] : [CONTROL_SQUARE_CLASS[size]])]) {
        // Bracket form, so a caller's h-<number> or h-[length] never wins over it (see classNames.ts).
        const m = /^(?:h|size)-\[max\((\d+)px,calc\(var\(--control-height-(\w+)\)\*var\(--control-scale,1\)\)\)\]$/.exec(cls);
        expect(m, cls).not.toBeNull();
        const [, min, name] = m ?? [];
        expect([Number(min), name]).toEqual([floor, size]);
        // Comfortable (and canvas reset): --control-scale is 1, even if a pack sets comfortable=0.3rem.
        expect(Math.max(Number(min), token * 1)).toBe(token);
        // Base Compact (ratio 0.8): 19.2, 22.4, 25.6px (matching the old h-6/h-7/h-8 under 0.2rem at 16px root).
        expect(Math.max(Number(min), token * baseRatio)).toBeCloseTo(token * 0.8, 9);
        // Contract minimum ratio (0.2 / 0.3 = 2/3): base xs (24 * 2/3 = 16) and a pack's min height (20) floor at 18px.
        expect(Math.max(Number(min), 20 * (0.2 / 0.3))).toBe(floor);
        expect(Math.max(Number(min), token * (0.2 / 0.3))).toBeCloseTo(Math.max(Number(floor), token * (0.2 / 0.3)), 9);
      }
    }
  });

  it('are what every sized control and FIELD_CLASS draw, with no h-6, h-7, h-8 or size-7, size-8 left', () => {
    const sizes: readonly ButtonSize[] = ['xs', 'sm', 'md', 'icon-sm', 'icon'];
    const expected = [CONTROL_HEIGHT_CLASS.xs, CONTROL_HEIGHT_CLASS.sm, CONTROL_HEIGHT_CLASS.md, CONTROL_SQUARE_CLASS.sm, CONTROL_SQUARE_CLASS.md];
    render(
      <>
        {sizes.map((size) => <Button key={size} size={size} testId={`b-${size}`}>x</Button>)}
        <Input testId="input" />
        <Select value="a" onValueChange={noop} testId="select"><SelectItem value="a">A</SelectItem></Select>
        <NativeSelect id="n" label="N" value="" onChange={noop} options={[]} testId="native" />
        {HEIGHTS.map((size) => (
          <ToggleGroup key={size} value="a" onValueChange={noop} size={size}>
            <ToggleGroupItem value="a" testId={`t-${size}`}>A</ToggleGroupItem>
          </ToggleGroup>
        ))}
      </>,
    );
    sizes.forEach((size, i) => { expect(screen.getByTestId(`b-${size}`).className).toContain(expected[i]); });
    for (const id of ['input', 'select', 'native']) expect(screen.getByTestId(id).className).toContain(CONTROL_HEIGHT_CLASS.md);
    for (const size of HEIGHTS) expect(screen.getByTestId(`t-${size}`).className).toContain(CONTROL_HEIGHT_CLASS[size]);
    expect(FIELD_CLASS.split(' ')).toContain(CONTROL_HEIGHT_CLASS.md);
    const old = /(^|\s)(h-6|h-7|h-8|size-7|size-8)(\s|$)/;
    for (const el of document.querySelectorAll('[data-part]')) expect(el.className).not.toMatch(old);
    expect(FIELD_CLASS).not.toMatch(old);
  });
});
