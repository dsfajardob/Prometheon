import { useState } from 'react';
import type { ReactElement } from 'react';
import { act, cleanup, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import {
  Badge,
  Button,
  CommandDialog,
  CommandGroup,
  CommandInput,
  CommandItem,
  CommandList,
  ActionMenu,
  Dialog,
  DialogContent,
  DialogTitle,
  DropdownMenuItem,
  DrawerShell,
  ErrorBanner,
  NodeStatusBadge,
  Panel,
  PortPill,
  QuotaStatusBadge,
  RunStatusBadge,
  Input,
  SettingRow,
  THEME_STORAGE_KEY,
  Tabs,
  TabsContent,
  TabsList,
  TabsTrigger,
  ThemeToggle,
  Toaster,
  TokenChip,
  clearToasts,
  isDialogOpen,
  isEditableElementFocused,
  setThemePreference,
  toast,
} from './index';
import type {
  UiNodeStatus,
  UiPortDataType,
  UiRunStatus,
} from './index';

afterEach(() => {
  cleanup();
});

describe('@prometheon/ui primitives (1440x900 desktop baseline)', () => {
  it('runs against the 1440x900 desktop viewport baseline', () => {
    expect(window.innerWidth).toBe(1440);
    expect(window.innerHeight).toBe(900);
  });

  it('renders Button with click handler and respects disabled state', () => {
    const onRun = vi.fn<() => void>();
    const onDisabledClick = vi.fn<() => void>();

    render(
      <div>
        <Button
          variant="primary"
          size="md"
          onClick={onRun}
          ariaLabel="Run flow"
          testId="run-btn"
        >
          Run Flow
        </Button>
        <Button
          variant="danger"
          size="sm"
          disabled
          onClick={onDisabledClick}
          testId="cancel-btn"
        >
          Cancel
        </Button>
      </div>,
    );

    const runButton = screen.getByTestId('run-btn');
    expect(runButton instanceof HTMLButtonElement).toBe(true);
    if (runButton instanceof HTMLButtonElement) {
      expect(runButton.type).toBe('button');
      expect(runButton.disabled).toBe(false);
    }
    expect(runButton.getAttribute('aria-label')).toBe('Run flow');
    fireEvent.click(runButton);
    expect(onRun).toHaveBeenCalledTimes(1);

    const cancelButton = screen.getByTestId('cancel-btn');
    expect(cancelButton instanceof HTMLButtonElement).toBe(true);
    if (cancelButton instanceof HTMLButtonElement) {
      expect(cancelButton.disabled).toBe(true);
    }
    fireEvent.click(cancelButton);
    expect(onDisabledClick).toHaveBeenCalledTimes(0);
  });

  it('renders Badge tones cleanly', () => {
    render(
      <Badge tone="accent" testId="accent-badge">
        Loop Guard
      </Badge>,
    );

    const badge = screen.getByTestId('accent-badge');
    expect(badge.textContent).toBe('Loop Guard');
    expect(badge.className).toContain('text-status-accent');
  });

  it('renders all NodeStatusBadge states including RolledBack, Skipped, and Running', () => {
    const statuses: readonly UiNodeStatus[] = [
      'Pending',
      'Running',
      'Succeeded',
      'Skipped',
      'Failed',
      'Cancelled',
      'RolledBack',
    ];

    render(
      <div>
        {statuses.map((status) => (
          <NodeStatusBadge
            key={status}
            status={status}
            testId={`node-status-${status}`}
          />
        ))}
      </div>,
    );

    const running = screen.getByTestId('node-status-Running');
    expect(running.textContent).toBe('Running');
    expect(running.className).toContain('text-status-running');

    const skipped = screen.getByTestId('node-status-Skipped');
    expect(skipped.textContent).toBe('Skipped');
    expect(skipped.className).toContain('text-secondary-foreground');

    const rolledBack = screen.getByTestId('node-status-RolledBack');
    expect(rolledBack.textContent).toBe('Rolled Back');
    expect(rolledBack.className).toContain('text-status-warning');

    const succeeded = screen.getByTestId('node-status-Succeeded');
    expect(succeeded.textContent).toBe('Succeeded');
    expect(succeeded.className).toContain('text-status-success');

    const failed = screen.getByTestId('node-status-Failed');
    expect(failed.textContent).toBe('Failed');
    expect(failed.className).toContain('text-status-error');
  });

  it('renders all RunStatusBadge states', () => {
    const statuses: readonly UiRunStatus[] = [
      'Queued',
      'Running',
      'Succeeded',
      'Failed',
      'Cancelled',
      'Interrupted',
    ];

    render(
      <div>
        {statuses.map((status) => (
          <RunStatusBadge
            key={status}
            status={status}
            testId={`run-status-${status}`}
          />
        ))}
      </div>,
    );

    expect(screen.getByTestId('run-status-Queued').textContent).toBe('Queued');
    expect(screen.getByTestId('run-status-Running').className).toContain(
      'text-status-running',
    );
    expect(screen.getByTestId('run-status-Succeeded').className).toContain(
      'text-status-success',
    );
    expect(screen.getByTestId('run-status-Failed').className).toContain(
      'text-status-error',
    );
    expect(screen.getByTestId('run-status-Cancelled').textContent).toBe(
      'Cancelled',
    );
    const interrupted = screen.getByTestId('run-status-Interrupted');
    expect(interrupted.textContent).toBe('Interrupted');
    expect(interrupted.className).toContain('text-status-warning');
  });

  it('renders QuotaStatusBadge for Healthy, Warning, and Exhausted with optional detail', () => {
    render(
      <div>
        <QuotaStatusBadge kind="Healthy" testId="quota-healthy" />
        <QuotaStatusBadge
          kind="Warning"
          detail="85% window used"
          testId="quota-warning"
        />
        <QuotaStatusBadge
          kind="Exhausted"
          detail="codex 429"
          testId="quota-exhausted"
        />
      </div>,
    );

    const healthy = screen.getByTestId('quota-healthy');
    expect(healthy.textContent).toContain('Quota Healthy');
    expect(healthy.className).toContain('text-status-success');

    const warning = screen.getByTestId('quota-warning');
    expect(warning.textContent).toContain('Quota Warning');
    expect(warning.textContent).toContain('85% window used');
    expect(warning.className).toContain('text-status-warning');

    const exhausted = screen.getByTestId('quota-exhausted');
    expect(exhausted.textContent).toContain('Quota Exhausted');
    expect(exhausted.textContent).toContain('codex 429');
    expect(exhausted.className).toContain('text-status-error');
  });

  it('formats input, output, and total token sum in TokenChip', () => {
    render(
      <div>
        <TokenChip
          inputTokens={1250}
          outputTokens={350}
          testId="token-full"
        />
        <TokenChip
          inputTokens={1250}
          outputTokens={350}
          compact
          testId="token-compact"
        />
      </div>,
    );

    const fullChip = screen.getByTestId('token-full');
    expect(fullChip.className).toContain('font-mono');
    expect(fullChip.className).toContain('tabular-nums');
    expect(fullChip.textContent).toContain('1,250 in');
    expect(fullChip.textContent).toContain('350 out');
    expect(fullChip.textContent).toContain('1,600 tok');

    const compactChip = screen.getByTestId('token-compact');
    expect(compactChip.textContent).toBe('1,600 tok');
    expect(compactChip.getAttribute('title')).toBe(
      'Input: 1,250 | Output: 350 | Total: 1,600',
    );
  });

  it('renders PortPill for all 5 data types and highlights loop feedback ports', () => {
    const dataTypes: readonly UiPortDataType[] = [
      'Text',
      'Json',
      'Asset',
      'Workspace',
      'Any',
    ];

    const { container } = render(
      <div>
        {dataTypes.map((dataType) => (
          <PortPill
            key={dataType}
            label={`Port ${dataType}`}
            dataType={dataType}
            direction="Input"
          />
        ))}
        <PortPill
          label="Loop Feedback"
          dataType="Any"
          direction="Input"
          isLoopFeedback
        />
        <PortPill
          label="Result Out"
          dataType="Json"
          direction="Output"
        />
      </div>,
    );

    for (const dataType of dataTypes) {
      const matches = container.querySelectorAll(
        `[data-port-type="${dataType}"]`,
      );
      expect(matches.length).toBeGreaterThanOrEqual(1);
      expect(container.textContent).toContain(`Port ${dataType}`);
    }

    const loopPort = container.querySelector('[data-loop-feedback="true"]');
    expect(loopPort).not.toBeNull();
    if (loopPort !== null) {
      expect(loopPort.textContent).toContain('Loop Feedback');
      expect(loopPort.textContent).toContain('Loop');
      expect(loopPort.className).toContain('border-status-warning/50');
    }

    const outputPort = container.querySelector('[data-direction="Output"]');
    expect(outputPort).not.toBeNull();
    if (outputPort !== null) {
      expect(outputPort.className).toContain('flex-row-reverse');
    }
  });

  it('renders DrawerShell and triggers onClose when close button is clicked', () => {
    const onClose = vi.fn<() => void>();

    render(
      <DrawerShell
        title="Harness Inspector"
        subtitle="node_coder_1"
        onClose={onClose}
        headerActions={<Badge tone="info">iter 2</Badge>}
        testId="inspector-drawer"
      >
        <div>Live terminal telemetry</div>
      </DrawerShell>,
    );

    const drawer = screen.getByTestId('inspector-drawer');
    expect(drawer.style.width).toBe('420px');
    expect(drawer.className).toContain('max-w-[45vw]');
    expect(screen.getByTestId('drawer-resize-handle')).toBeTruthy();
    expect(drawer.textContent).toContain('Harness Inspector');
    expect(drawer.textContent).toContain('node_coder_1');
    expect(drawer.textContent).toContain('iter 2');
    expect(drawer.textContent).toContain('Live terminal telemetry');

    const closeButton = screen.getByRole('button', { name: 'Close drawer' });
    fireEvent.click(closeButton);
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it('renders ErrorBanner when messages exist, invokes onDismiss, and returns null when empty', () => {
    const { container: emptyContainer } = render(
      <ErrorBanner messages={[]} testId="empty-banner" />,
    );
    expect(emptyContainer.firstChild).toBeNull();
    expect(screen.queryByTestId('empty-banner')).toBeNull();

    const onDismiss = vi.fn<() => void>();
    render(
      <ErrorBanner
        title="Graph Validation Failed"
        messages={[
          'Unguarded cycle detected between node_a and node_b',
          'Incompatible port types: Text -> Workspace',
        ]}
        onDismiss={onDismiss}
        testId="error-banner"
      />,
    );

    const banner = screen.getByTestId('error-banner');
    expect(banner.getAttribute('role')).toBe('alert');
    expect(banner.textContent).toContain('Graph Validation Failed');
    expect(banner.textContent).toContain(
      'Unguarded cycle detected between node_a and node_b',
    );
    expect(banner.textContent).toContain(
      'Incompatible port types: Text -> Workspace',
    );

    const dismissButton = screen.getByRole('button', { name: 'Dismiss error' });
    fireEvent.click(dismissButton);
    expect(onDismiss).toHaveBeenCalledTimes(1);
  });

  it('renders Panel with optional title and children', () => {
    render(
      <Panel title="Loop Policy" testId="policy-panel">
        <span>Max iterations: 5</span>
      </Panel>,
    );

    const panel = screen.getByTestId('policy-panel');
    expect(panel.textContent).toContain('Loop Policy');
    expect(panel.textContent).toContain('Max iterations: 5');
  });

  it('switches and persists Light / Dark / System themes synchronously and guards editable keyboard focus', () => {
    setThemePreference('light');
    render(<ThemeToggle />);

    const toggle = screen.getByTestId('theme-toggle');
    expect(toggle.getAttribute('data-theme-preference')).toBe('light');
    expect(document.documentElement.classList.contains('dark')).toBe(false);

    fireEvent.click(screen.getByTestId('theme-option-dark'));
    expect(localStorage.getItem(THEME_STORAGE_KEY)).toBe('dark');
    expect(document.documentElement.classList.contains('dark')).toBe(true);
    expect(toggle.getAttribute('data-resolved-theme')).toBe('dark');

    fireEvent.click(screen.getByTestId('theme-option-light'));
    expect(localStorage.getItem(THEME_STORAGE_KEY)).toBe('light');
    expect(document.documentElement.classList.contains('dark')).toBe(false);

    const input = document.createElement('input');
    document.body.appendChild(input);
    input.focus();
    expect(isEditableElementFocused()).toBe(true);
    input.blur();
    document.body.removeChild(input);
    expect(isEditableElementFocused(document.body)).toBe(false);
    expect(isDialogOpen()).toBe(false);
    const dialog = document.createElement('div');
    dialog.setAttribute('role', 'alertdialog');
    document.body.appendChild(dialog);
    expect(isDialogOpen()).toBe(true);
    document.body.removeChild(dialog);
  });

  it('renders standardized shadcn Tabs, CommandDialog, and Undo Toaster cleanly', () => {
    clearToasts();
    const onSelectAgent = vi.fn<() => void>();
    const onUndo = vi.fn<() => void>();

    render(
      <div>
        <Tabs defaultValue="config">
          <TabsList ariaLabel="Inspector sections">
            <TabsTrigger value="config" testId="tab-config">
              Configure
            </TabsTrigger>
            <TabsTrigger value="logs" testId="tab-logs">
              Logs
            </TabsTrigger>
          </TabsList>
          <TabsContent value="config">Config Body</TabsContent>
          <TabsContent value="logs">Logs Body</TabsContent>
        </Tabs>

        <CommandDialog
          open
          onOpenChange={vi.fn<(open: boolean) => void>()}
          title="Quick Add Node"
          testId="quick-command-dialog"
        >
          <CommandInput testId="cmd-search" />
          <CommandList>
            <CommandGroup heading="Agents">
              <CommandItem
                keywords={['Backend Dev', 'Code']}
                onSelect={onSelectAgent}
                testId="cmd-item-backend"
              >
                Backend Dev
              </CommandItem>
            </CommandGroup>
          </CommandList>
        </CommandDialog>

        <Toaster />
      </div>,
    );

    expect(screen.getByText('Config Body')).toBeTruthy();
    fireEvent.click(screen.getByTestId('tab-logs'));
    expect(screen.getByText('Logs Body')).toBeTruthy();

    fireEvent.click(screen.getByTestId('cmd-item-backend'));
    expect(onSelectAgent).toHaveBeenCalledTimes(1);

    let id = '';
    act(() => {
      id = toast.info('Node deleted', {
        action: { label: 'Undo', onClick: onUndo },
        durationMs: 0,
      });
    });
    fireEvent.click(screen.getByTestId(`toast-action-${id}`));
    expect(onUndo).toHaveBeenCalledTimes(1);
  });

  it.each([
    ['app default', 'app_default', false, null, false],
    ['changed by the user', 'user', false, null, true],
    ['from your settings in a project', 'user', true, 'From your settings', false],
    ['set for this project', 'project', true, 'Set for this project', true],
  ] as const)('SettingRow shows its source when %s', (_name, source, inProject, sourceText, canReset) => {
    const onReset = vi.fn<() => void>();
    render(
      <SettingRow label="Theme" description="Light or dark" source={source} inProject={inProject} onReset={onReset} error="Not allowed" focused testId="row">
        {(control) => <input {...control} />}
      </SettingRow>,
    );
    const describedBy = ['Light or dark', sourceText, 'Not allowed'].filter((text) => text !== null).join(' ');
    expect(screen.getByRole('textbox', { name: 'Theme', description: describedBy })).toBeDefined();
    expect(screen.queryByTestId('row-source')?.textContent ?? null).toBe(sourceText);
    expect(screen.queryByTestId('row-reset') !== null).toBe(canReset);
    if (canReset) fireEvent.click(screen.getByTestId('row-reset'));
    expect(onReset).toHaveBeenCalledTimes(canReset ? 1 : 0);
    expect(screen.getByRole('alert').textContent).toBe('Not allowed');
    expect(document.activeElement).toBe(screen.getByTestId('row'));
  });

  it('Input fills its row unless the caller gives it a width; a max- or min-width keeps the full width', () => {
    render(
      <>
        <Input testId="input-plain" />
        <Input testId="input-narrow" className="w-20 tabular-nums" />
        <Input testId="input-capped" className="max-w-xs min-w-16" />
        <Input testId="input-responsive" className="md:w-40" />
      </>,
    );
    const classes = (testId: string): string[] => screen.getByTestId(testId).className.split(' ');
    expect(classes('input-plain')).toContain('w-full');
    expect(classes('input-narrow')).toContain('w-20');
    expect(classes('input-narrow')).not.toContain('w-full');
    expect(classes('input-capped')).toContain('w-full');
    expect(classes('input-responsive')).toContain('w-full');
  });

  it('SettingRow names a plain control by its label and describes it only by the text it shows', () => {
    render(
      <SettingRow label="Start page" source="app_default" testId="row">
        {(control) => <select {...control}><option>Home</option></select>}
      </SettingRow>,
    );
    const select = screen.getByRole('combobox', { name: 'Start page' });
    expect(select.hasAttribute('aria-describedby')).toBe(false);
    expect(screen.getByText('Start page').getAttribute('for')).toBe(select.id);
  });

  it('keeps the focus inside an open dialog and gives it back to its opener, with the keyboard only', () => {
    function Opener(): ReactElement {
      const [open, setOpen] = useState(false);
      return (
        <>
          <Button testId="dialog-opener" onClick={(): void => { setOpen(true); }}>Rename</Button>
          <Dialog open={open} onOpenChange={setOpen}>
            <DialogContent testId="trap-dialog">
              <DialogTitle>Rename</DialogTitle>
              <input aria-label="Name" />
              <Button testId="dialog-save">Save</Button>
            </DialogContent>
          </Dialog>
        </>
      );
    }
    render(<Opener />);
    const opener = screen.getByTestId('dialog-opener');
    opener.focus();
    // Enter on a focused button is its click.
    fireEvent.click(opener);
    const name = screen.getByRole('textbox', { name: 'Name' });
    const close = screen.getByRole('button', { name: 'Close dialog' });
    expect(document.activeElement).toBe(name);
    fireEvent.keyDown(name, { key: 'Tab', shiftKey: true });
    expect(document.activeElement).toBe(close);
    fireEvent.keyDown(close, { key: 'Tab' });
    expect(document.activeElement).toBe(name);
    fireEvent.keyDown(name, { key: 'Escape' });
    expect(screen.queryByTestId('trap-dialog')).toBeNull();
    expect(document.activeElement).toBe(opener);
  });

  it('covers the whole window even inside a spaced list: the scrim takes no margin', () => {
    render(
      <div className="space-y-5">
        <p>Above</p>
        <Dialog open onOpenChange={(): void => undefined}>
          <DialogContent testId="spaced-dialog"><DialogTitle>Spaced</DialogTitle></DialogContent>
        </Dialog>
        <p>Below</p>
      </div>,
    );
    const scrim = screen.getByTestId('spaced-dialog').parentElement;
    expect(scrim?.className.split(/\s+/)).toEqual(expect.arrayContaining(['fixed', 'inset-0', 'm-0']));
  });

  it('gives the focus back to the menu trigger when a menu item opened the dialog', () => {
    function FromMenu(): ReactElement {
      const [open, setOpen] = useState(false);
      return (
        <>
          <ActionMenu ariaLabel="More actions" testId="menu-trigger">
            <DropdownMenuItem testId="menu-edit" onSelect={(): void => { setOpen(true); }}>Edit</DropdownMenuItem>
          </ActionMenu>
          <Dialog open={open} onOpenChange={setOpen}>
            <DialogContent testId="menu-dialog"><DialogTitle>Edit</DialogTitle></DialogContent>
          </Dialog>
        </>
      );
    }
    render(<FromMenu />);
    const trigger = screen.getByTestId('menu-trigger');
    trigger.focus();
    fireEvent.click(trigger);
    screen.getByTestId('menu-edit').focus();
    fireEvent.click(screen.getByTestId('menu-edit'));
    expect(screen.getByTestId('menu-dialog')).toBeTruthy();
    fireEvent.keyDown(document.activeElement ?? document.body, { key: 'Escape' });
    expect(screen.queryByTestId('menu-dialog')).toBeNull();
    expect(document.activeElement).toBe(trigger);
  });
});
