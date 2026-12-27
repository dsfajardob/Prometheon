import { cleanup, render, screen } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { setLocale } from '@prometheon/ui';
import { createInitialFormValues } from './helpers';
import { RunSection } from './RunSection';
import { ScopeSection } from './shared';

afterEach(() => { cleanup(); setLocale('en'); });

describe('agent form sections in Spanish (LANGUAGE-05C)', () => {
  it('names the run modes and the scope in Spanish', () => {
    setLocale('es');
    render(
      <>
        <RunSection values={createInitialFormValues(null, null, [])} submitting={false} getFieldError={(): undefined => undefined} setValues={vi.fn()} clearLocalErrors={vi.fn()} resumeSupported={false} />
        <ScopeSection isEditing hasProjectContext={false} effectiveProjectId={null} scope="global" submitting={false} setValues={vi.fn()} clearLocalErrors={vi.fn()} />
      </>,
    );
    expect([screen.getByTestId('agent-context-mode-fresh').textContent, screen.getByTestId('agent-context-mode-resume').getAttribute('title')]).toEqual(['Desde cero', 'Esta CLI no puede continuar una conversación anterior']);
    expect(screen.getByText('Biblioteca global')).toBeTruthy();
  });
});
