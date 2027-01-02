import { useState } from 'react';
import type { ReactElement } from 'react';
import { cleanup, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import {
  FieldErrorText,
  IdenticonAvatar,
  NativeSelect,
  PromptTextarea,
  computeIdenticonCells,
} from './index';
import type { NativeSelectOption } from './index';

afterEach(() => {
  cleanup();
});

interface ControlledPromptHarnessProps {
  readonly initialValue: string;
  readonly variables?: readonly string[];
  readonly showMetrics?: boolean;
  readonly warnCharThreshold?: number;
  readonly warningMessage?: string;
  readonly error?: string | null;
  readonly disabled?: boolean;
}

function ControlledPromptHarness(
  props: ControlledPromptHarnessProps,
): ReactElement {
  const {
    initialValue,
    variables,
    showMetrics,
    warnCharThreshold,
    warningMessage,
    error,
    disabled,
  } = props;
  const [value, setValue] = useState<string>(initialValue);

  return (
    <PromptTextarea
      id="main-prompt"
      label="Main Prompt"
      value={value}
      onChange={setValue}
      variables={variables}
      showMetrics={showMetrics}
      warnCharThreshold={warnCharThreshold}
      warningMessage={warningMessage}
      error={error}
      disabled={disabled}
    />
  );
}

describe('@prometheon/ui SPEC-002 primitives (1440x900 desktop baseline)', () => {
  it('renders FieldErrorText only for non-blank messages with alert role and optional id', () => {
    const { container: nullContainer } = render(
      <FieldErrorText id="err-null" message={null} />,
    );
    expect(nullContainer.firstChild).toBeNull();

    const { container: blankContainer } = render(
      <FieldErrorText id="err-blank" message="   " />,
    );
    expect(blankContainer.firstChild).toBeNull();

    render(
      <FieldErrorText
        id="agent-name-error"
        message="Agent name must be unique"
      />,
    );
    const alert = screen.getByRole('alert');
    expect(alert.id).toBe('agent-name-error');
    expect(alert.textContent).toBe('Agent name must be unique');
    expect(alert.className).toContain('text-destructive');
  });

  it('produces deterministic symmetric 5x5 identicons and falls back to img when avatarUrl is provided', () => {
    const first = computeIdenticonCells('agt_01JALPHA');
    const repeat = computeIdenticonCells('agt_01JALPHA');
    const other = computeIdenticonCells('agt_01JBETA');

    expect(first).toEqual(repeat);
    expect(first.cells).toHaveLength(25);
    expect(first.cells.some(Boolean)).toBe(true);

    // Verify 5x5 horizontal mirror symmetry for every row
    for (let row = 0; row < 5; row += 1) {
      expect(first.cells[row * 5 + 0]).toBe(first.cells[row * 5 + 4]);
      expect(first.cells[row * 5 + 1]).toBe(first.cells[row * 5 + 3]);
    }

    const differs =
      first.color !== other.color ||
      first.cells.some((cell, idx) => cell !== other.cells[idx]);
    expect(differs).toBe(true);

    const { unmount } = render(
      <IdenticonAvatar seed="agt_01JALPHA" name="Architect" size={40} />,
    );
    const svg = screen.getByTestId('identicon-avatar');
    expect(svg.tagName.toLowerCase()).toBe('svg');
    expect(svg.getAttribute('data-seed')).toBe('agt_01JALPHA');
    expect(svg.getAttribute('aria-label')).toBe('Architect');
    expect(svg.getAttribute('width')).toBe('40');
    const firstMarkup = svg.innerHTML;
    unmount();

    const { unmount: unmountSecond } = render(
      <IdenticonAvatar seed="agt_01JALPHA" name="Architect" size={40} />,
    );
    expect(screen.getByTestId('identicon-avatar').innerHTML).toBe(firstMarkup);
    unmountSecond();

    render(
      <IdenticonAvatar
        seed="agt_01JALPHA"
        name="QA Reviewer"
        avatarUrl="https://example.local/avatars/qa.png"
        size={44}
      />,
    );
    expect(screen.queryByTestId('identicon-avatar')).toBeNull();
    const img = screen.getByRole('img', { name: 'QA Reviewer' });
    expect(img instanceof HTMLImageElement).toBe(true);
    if (img instanceof HTMLImageElement) {
      expect(img.src).toBe('https://example.local/avatars/qa.png');
      expect(img.width).toBe(44);
      expect(img.height).toBe(44);
    }
  });

  it('handles controlled value changes, disabled states/options, and error accessibility in NativeSelect', () => {
    const onChange = vi.fn<(value: string) => void>();
    const options: readonly NativeSelectOption[] = [
      { value: 'ClaudeCode', label: 'Claude Code (v1.0)' },
      { value: 'Codex', label: 'Codex CLI (v0.9)' },
      { value: 'Hermes', label: 'Hermes (Not Installed)', disabled: true },
    ];

    const { rerender } = render(
      <NativeSelect
        id="provider-select"
        label="CLI Provider"
        value="ClaudeCode"
        onChange={onChange}
        options={options}
        placeholder="Select a CLI provider"
        hint="Only installed local CLIs can be selected"
      />,
    );

    const select = screen.getByLabelText('CLI Provider');
    expect(select instanceof HTMLSelectElement).toBe(true);
    if (select instanceof HTMLSelectElement) {
      expect(select.value).toBe('ClaudeCode');
      expect(select.disabled).toBe(false);
      const hermesOption = Array.from(select.options).find(
        (opt) => opt.value === 'Hermes',
      );
      expect(hermesOption?.disabled).toBe(true);
    }
    expect(select.getAttribute('aria-invalid')).toBe('false');

    fireEvent.change(select, { target: { value: 'Codex' } });
    expect(onChange).toHaveBeenCalledWith('Codex');

    rerender(
      <NativeSelect
        id="provider-select"
        label="CLI Provider"
        value="Codex"
        onChange={onChange}
        options={options}
        disabled
        error="Selected provider is not installed on host PATH"
      />,
    );

    const disabledSelect = screen.getByLabelText('CLI Provider');
    expect(disabledSelect instanceof HTMLSelectElement).toBe(true);
    if (disabledSelect instanceof HTMLSelectElement) {
      expect(disabledSelect.disabled).toBe(true);
      expect(disabledSelect.value).toBe('Codex');
    }
    expect(disabledSelect.getAttribute('aria-invalid')).toBe('true');
    expect(disabledSelect.getAttribute('aria-describedby')).toBe(
      'provider-select-error',
    );

    const errorAlert = screen.getByRole('alert');
    expect(errorAlert.id).toBe('provider-select-error');
    expect(errorAlert.textContent).toBe(
      'Selected provider is not installed on host PATH',
    );
  });

  it('inserts variable chips at cursor position in PromptTextarea and restores focus and caret', () => {
    render(
      <ControlledPromptHarness
        initialValue="Review target in workspace now."
        variables={['{{brief}}', '{{project.root_path}}']}
        showMetrics
      />,
    );

    const textarea = screen.getByLabelText('Main Prompt');
    expect(textarea instanceof HTMLTextAreaElement).toBe(true);
    if (!(textarea instanceof HTMLTextAreaElement)) {
      return;
    }

    // Insert at mid-string cursor position
    textarea.focus();
    textarea.setSelectionRange(7, 7);
    fireEvent.click(screen.getByRole('button', { name: '{{brief}}' }));

    expect(textarea.value).toBe('Review {{brief}}target in workspace now.');
    expect(document.activeElement).toBe(textarea);
    expect(textarea.selectionStart).toBe(7 + '{{brief}}'.length);
    expect(textarea.selectionEnd).toBe(7 + '{{brief}}'.length);

    // Replace an active selection range ("workspace") with {{project.root_path}}
    const workspaceStart = textarea.value.indexOf('workspace');
    const workspaceEnd = workspaceStart + 'workspace'.length;
    textarea.setSelectionRange(workspaceStart, workspaceEnd);
    fireEvent.click(
      screen.getByRole('button', { name: '{{project.root_path}}' }),
    );

    const expectedAfterReplace =
      'Review {{brief}}target in {{project.root_path}} now.';
    expect(textarea.value).toBe(expectedAfterReplace);
    expect(textarea.selectionStart).toBe(
      workspaceStart + '{{project.root_path}}'.length,
    );
    expect(textarea.selectionEnd).toBe(
      workspaceStart + '{{project.root_path}}'.length,
    );

    const metrics = screen.getByTestId('main-prompt-metrics');
    expect(metrics.textContent).toBe(
      `${String(expectedAfterReplace.length)} chars · ~${String(Math.floor(expectedAfterReplace.length / 4))} tokens`,
    );
  });

  it('displays non-blocking amber warning above 8000 chars and error state when invalid in PromptTextarea', () => {
    const exactBoundary = 'a'.repeat(8000);
    const { rerender } = render(
      <PromptTextarea
        id="core-instruction"
        label="Core Instruction"
        value={exactBoundary}
        onChange={vi.fn<(value: string) => void>()}
        showMetrics
        warnCharThreshold={8000}
      />,
    );

    expect(screen.getByTestId('core-instruction-metrics').textContent).toBe(
      '8000 chars · ~2000 tokens',
    );
    expect(screen.queryByRole('status')).toBeNull();
    expect(
      screen.getByLabelText('Core Instruction').getAttribute('aria-invalid'),
    ).toBe('false');

    const overThreshold = 'a'.repeat(8005);
    rerender(
      <PromptTextarea
        id="core-instruction"
        label="Core Instruction"
        value={overThreshold}
        onChange={vi.fn<(value: string) => void>()}
        showMetrics
        warnCharThreshold={8000}
        warningMessage="Instruction exceeds 8,000 chars; runs may consume extra tokens."
      />,
    );

    expect(screen.getByTestId('core-instruction-metrics').textContent).toBe(
      '8005 chars · ~2001 tokens',
    );
    const warning = screen.getByRole('status');
    expect(warning.textContent).toContain(
      'Instruction exceeds 8,000 chars; runs may consume extra tokens.',
    );
    expect(warning.className).toContain('text-status-warning');
    // Warning is non-blocking: aria-invalid remains false
    expect(
      screen.getByLabelText('Core Instruction').getAttribute('aria-invalid'),
    ).toBe('false');

    rerender(
      <PromptTextarea
        id="core-instruction"
        label="Core Instruction"
        value=""
        onChange={vi.fn<(value: string) => void>()}
        error="Main prompt is required"
      />,
    );
    const invalidTextarea = screen.getByLabelText('Core Instruction');
    expect(invalidTextarea.getAttribute('aria-invalid')).toBe('true');
    expect(invalidTextarea.getAttribute('aria-describedby')).toBe(
      'core-instruction-error',
    );
    expect(screen.getByRole('alert').textContent).toBe(
      'Main prompt is required',
    );
  });
});
