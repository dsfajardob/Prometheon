import { cleanup, render, screen } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { ReactElement } from 'react';
import type { Project, TriggerConfig } from '@prometheon/contracts';
import { setLocale } from '@prometheon/ui';
import { TriggerEditorModal } from './TriggerEditorModal';
import { TriggersTab } from './TriggersTab';
import type { TriggersClient } from './TriggersTab';

const project: Project = {
  id: 'prj_1', name: 'App', description: '', root_path: '/tmp/app', asset_output_subdir: 'assets',
  linked_folders: [], core_instruction: '', created_at_utc_ms: 1, updated_at_utc_ms: 1,
};
const trigger: TriggerConfig = {
  id: 'on', project_id: project.id, name: 'Revisión diaria', enabled: true, daily_ceiling: 2, overlap: 'queue',
  kind: { kind: 'schedule', schedule: { every: 'interval', minutes: 30 } },
  launch: { title: 'Nightly {time}', brief: '', yolo_enabled: false, turns: [] },
  created_at_utc_ms: 1, updated_at_utc_ms: 1,
};
const client = {
  listProjectTriggers: vi.fn().mockResolvedValue([trigger]),
  listTriggerRuns: vi.fn().mockResolvedValue([]),
} satisfies TriggersClient;

beforeEach(() => { setLocale('es'); });
afterEach(() => { cleanup(); setLocale(null); });

describe('triggers in Spanish', () => {
  /** A screen, Spanish text it shows, and English chrome that must be gone; names and saved titles stay as written. */
  const SCREENS: readonly (readonly [string, () => ReactElement, readonly string[], readonly string[]])[] = [
    ['triggers tab', () => <TriggersTab project={project} flows={[]} spec003Client={client} />,
      ['Revisión diaria', 'Disparadores', 'Cada 30 min', 'Hasta 2 al día', 'Iniciar ahora', 'Aún no hay inicios'], ['Start now', 'Every 30 min', 'a day']],
    ['trigger editor', () => <TriggerEditorModal trigger={null} flows={[]} onSave={async () => {}} onClose={() => {}} />,
      ['Nuevo disparador', 'Con un horario', 'lun', 'Guardar el disparador', 'Marcadores: {time}'], ['New trigger', 'Save trigger', 'On a schedule']],
  ];

  it.each(SCREENS)('%s', async (_name, view, spanish, english) => {
    render(view());
    await screen.findAllByText(new RegExp(spanish[0] ?? ''));
    const text = document.body.textContent + Array.from(document.querySelectorAll('input, textarea')).map((el) => el.getAttribute('placeholder') ?? '').join(' ');
    for (const words of spanish) expect(text).toContain(words);
    for (const words of english) expect(text).not.toContain(words);
  });
});
