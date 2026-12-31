import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import type {
  HarnessCapabilities,
  HarnessCommandReport,
  HarnessCommandSpec,
  HarnessDefinitionFile,
  HarnessOverview,
} from '@prometheon/contracts';
import { createDefinitionRegistry } from '@prometheon/domain';
import { createDefaultPluginRegistry, piHarnessScreenPlugin } from '../registry';
import { HarnessScreenShell } from './HarnessScreenShell';
import { derivePiBillingMode } from './PiScreen';

const PI_CAPABILITIES: HarnessCapabilities = {
  structured_stream: false,
  system_prompt: true,
  resume: false,
  fork: false,
  reasoning_stream: false,
  mcp: false,
  sub_agents: false,
  plan_windows: false,
  list_models: false,
  asset_generation: false,
  reasoning: false,
  session_resume: false,
  session_fork: false,
  cost_reporting: false,
  web_tools: false,
  permission_rules: false,
  local_model_server: false,
};

function toCommandSpec(binaryName: string, def: HarnessDefinitionFile['commands'][number]): HarnessCommandSpec {
  const args = def.args ?? null;
  return {
    command: def.command,
    label: def.label,
    description: def.description,
    cli_args_preview: args !== null ? `${binaryName} ${args.join(' ')}` : def.command,
    args,
    output_parser: def.output_parser ?? null,
  };
}

function makePiOverview(overrides?: {
  readonly capabilities?: Partial<HarnessCapabilities>;
  readonly installed?: boolean;
  readonly version?: string | null;
  readonly login?: HarnessOverview['detection']['login'];
  readonly loginArgs?: string[];
}): HarnessOverview {
  const defRegistry = createDefinitionRegistry();
  const piDef = defRegistry.getHarness('Pi');
  if (piDef === undefined) {
    throw new Error('Missing bundled Pi harness definition');
  }
  const installed = overrides?.installed ?? true;
  return {
    descriptor: {
      harness_id: piDef.harness_id,
      harness_class: piDef.harness_class,
      display_name: piDef.display_name,
      binary_name: piDef.binary_name,
      capabilities: { ...PI_CAPABILITIES, ...overrides?.capabilities },
      commands: piDef.commands.map((cmd) =>
        toCommandSpec(
          piDef.binary_name,
          cmd.command === '/login' && overrides?.loginArgs !== undefined ? { ...cmd, args: overrides.loginArgs } : cmd,
        ),
      ),
      models: piDef.models,
      default_model: piDef.default_model ?? null,
      install_hint: piDef.install_hint ?? null,
      checked_versions: piDef.checked_versions ?? null,
    },
    detection: {
      harness_id: piDef.harness_id,
      installed,
      version: installed ? (overrides?.version ?? '1.8.0') : null,
      resolved_path: installed ? '/usr/local/bin/pi' : null,
      login: overrides?.login ?? 'signed_in',
    },
  };
}

describe('Pi harness definition, agent defaults, and PiScreen plugin', () => {
  afterEach(() => {
    cleanup();
    vi.restoreAllMocks();
  });

  it('ships Pi.json for Pi 1.8.0 with /login and /models, no placeholder models, and agt_cli_pi on Pi\'s own default model', () => {
    const defRegistry = createDefinitionRegistry();
    const piDef = defRegistry.getHarness('Pi');
    expect(piDef).toBeDefined();
    expect(piDef?.harness_class).toBe('PiHarness');
    expect(piDef?.checked_versions).toBe('1.8.0');
    expect(piDef?.install_hint).toBe('npm install -g @earendil-works/pi-coding-agent');
    expect(piDef?.commands.map((c) => c.command)).toEqual([
      '/login',
      '/models',
      '/list',
      '/model',
      '/thinking',
      '/session',
      '/tree',
      '/fork',
      '/compact',
      '/mcp',
    ]);
    expect(piDef?.commands[0]?.args).toEqual(['auth', 'check', '--json', '--no-refresh']);
    expect(piDef?.commands[0]?.output_parser).toBe('auth');
    expect(piDef?.commands[1]?.args).toEqual(['--list-models']);
    expect(piDef?.commands[1]?.output_parser).toBe('models');
    // `pi list` printed "No packages installed." on Pi 1.8.0 with stdin closed: shown as printed.
    expect(piDef?.commands[2]?.args).toEqual(['list']);
    expect(piDef?.commands[2]?.output_parser).toBeUndefined();
    expect(piDef?.models).toEqual([]);
    expect(piDef?.default_model).toBeUndefined();

    const piAgent = defRegistry.listAgents().find((a) => a.id === 'agt_cli_pi');
    expect(piAgent).toBeDefined();
    if (piAgent !== undefined && 'provider' in piAgent.runtime) {
      expect(piAgent.runtime.tools.web).toBe(false);
      expect(piAgent.runtime.effort).toBe('high');
      expect(piAgent.runtime.model).toBe('');
    } else {
      throw new Error('Expected agt_cli_pi to use cli_harness runtime');
    }
  });

  it('registers PiHarness in canvasPluginRegistry and renders PiScreen with capability notices and interactive commands at 1440x900', async () => {
    expect(window.innerWidth).toBe(1440);
    expect(window.innerHeight).toBe(900);

    const registry = createDefaultPluginRegistry();
    expect(registry.getHarnessScreen('PiHarness')).toBe(piHarnessScreenPlugin);

    const runCommand = vi.fn<(command: string) => Promise<HarnessCommandReport>>();
    render(
      <HarnessScreenShell
        overview={makePiOverview()}
        plugin={registry.getHarnessScreen('PiHarness')}
        runCommand={runCommand}
      />,
    );

    await waitFor(() => {
      expect(screen.getByTestId('pi-harness-screen')).toBeTruthy();
    });

    expect(screen.getByTestId('harness-screen-title').textContent).toBe('Pi');
    expect(screen.getByTestId('harness-checked-versions').textContent).toContain('1.8.0');

    // Capability notices for web_tools: false and permission_rules: false
    const webNotice = screen.getByTestId('pi-notice-no-web-tools');
    expect(webNotice.textContent).toContain('No built-in web tools');
    const permNotice = screen.getByTestId('pi-notice-no-permission-rules');
    expect(permNotice.textContent).toContain('No declarative permission rules');

    // One list of what lives inside Pi, in the shell: no second box of the same commands. /login
    // names no provider, so the daemon would refuse it here: it is listed inside, with no Run.
    expect(screen.queryByTestId('pi-interactive-commands')).toBeNull();
    const inside = screen.getByTestId('harness-inside-cli');
    for (const cmd of ['/login', '/model', '/session', '/tree']) {
      expect(inside.textContent).toContain(cmd);
    }
    expect(screen.queryByTestId('harness-command-run-/login')).toBeNull();
    expect(within(screen.getByTestId('harness-command-/login')).queryByRole('button')).toBeNull();
    expect(screen.getByTestId('harness-command-run-/models')).toBeTruthy();
    expect(screen.getByTestId('harness-command-run-/list')).toBeTruthy();
    expect(screen.getByTestId('harness-several-agents').textContent).toContain('Pi has no sub-agents of its own.');

    // Without a provider in /login's arguments the screen runs nothing and billing stays unknown
    expect(screen.queryByTestId('pi-check-billing-button')).toBeNull();
    expect(screen.getByTestId('pi-billing-description').textContent).toContain('/login');
    const billingBadge = screen.getByTestId('pi-billing-mode-badge');
    expect(billingBadge.textContent).toBe('Unknown');
    expect(screen.getByTestId('pi-billing-mode').getAttribute('data-billing-mode')).toBe('unknown');
    expect(screen.getByTestId('pi-billing-card').textContent).not.toMatch(/%/);
  });

  it('derives and displays factual billing modes (plan, billed, unknown) without inventing quota percentages', async () => {
    const planReport: HarnessCommandReport = {
      harness_id: 'Pi',
      command: '/login',
      invoked: 'pi auth check --json --no-refresh --provider anthropic',
      exit_code: 0,
      timed_out: false,
      executed_at_utc_ms: 1_797_300_000_000,
      sections: [
        {
          kind: 'facts',
          title: 'Sign-in',
          items: [
            { label: 'Signed in', value: 'Yes', tone: 'good' },
            { label: 'Billing', value: 'Plan', tone: 'neutral' },
          ],
        },
      ],
      raw: '{"status":"ready","provider":"anthropic","authType":"oauth"}\n',
    };
    const billedReport: HarnessCommandReport = {
      ...planReport,
      sections: [
        {
          kind: 'facts',
          title: 'Sign-in',
          items: [
            { label: 'Signed in', value: 'Yes', tone: 'good' },
            { label: 'Billing', value: 'Billed per token', tone: 'neutral' },
          ],
        },
      ],
      raw: '{"status":"ready","provider":"openai","authType":"api_key"}\n',
    };
    const unknownReport: HarnessCommandReport = {
      ...planReport,
      sections: [{ kind: 'text', title: 'Status', body: 'billing plan api_key' }],
      raw: '{"status":"ready","provider":"x"}\n',
    };

    expect(derivePiBillingMode(planReport)).toBe('plan');
    expect(derivePiBillingMode(billedReport)).toBe('billed');
    expect(derivePiBillingMode(unknownReport)).toBe('unknown');
    expect(derivePiBillingMode(null)).toBe('unknown');

    const runCommand = vi
      .fn<(command: string) => Promise<HarnessCommandReport>>()
      .mockResolvedValueOnce(planReport)
      .mockResolvedValueOnce(billedReport)
      .mockResolvedValueOnce(unknownReport);

    render(
      <HarnessScreenShell
        overview={makePiOverview({ loginArgs: ['auth', 'check', '--json', '--no-refresh', '--provider', 'anthropic'] })}
        plugin={piHarnessScreenPlugin}
        runCommand={runCommand}
      />,
    );

    await waitFor(() => {
      expect(screen.getByTestId('pi-check-billing-button')).toBeTruthy();
    });
    // With a provider named, /login answers here as well.
    expect(screen.getByTestId('harness-command-run-/login')).toBeTruthy();
    expect(within(screen.getByTestId('harness-inside-cli')).queryByText('/login')).toBeNull();

    // 1. Plan billing
    fireEvent.click(screen.getByTestId('pi-check-billing-button'));
    await waitFor(() => {
      expect(screen.getByTestId('pi-billing-mode-badge').textContent).toBe('Plan');
    });
    expect(screen.getByTestId('pi-billing-mode').getAttribute('data-billing-mode')).toBe('plan');
    expect(screen.getByTestId('pi-login-display-billing').textContent).toContain('Plan');
    expect(screen.getByTestId('pi-login-display').textContent).not.toMatch(/%\s*remaining/);

    // 2. Billed billing
    fireEvent.click(screen.getByTestId('pi-check-billing-button'));
    await waitFor(() => {
      expect(screen.getByTestId('pi-billing-mode-badge').textContent).toBe('Billed');
    });
    expect(screen.getByTestId('pi-billing-mode').getAttribute('data-billing-mode')).toBe('billed');
    expect(screen.getByTestId('pi-login-display-billing').textContent).toContain('Billed');
    expect(screen.getByTestId('pi-login-display').textContent).not.toMatch(/%\s*remaining/);

    // 3. Unknown billing
    fireEvent.click(screen.getByTestId('pi-check-billing-button'));
    await waitFor(() => {
      expect(screen.getByTestId('pi-billing-mode-badge').textContent).toBe('Unknown');
    });
    expect(screen.getByTestId('pi-billing-mode').getAttribute('data-billing-mode')).toBe('unknown');
    expect(screen.getByTestId('pi-login-display-billing').textContent).toContain('Unknown');
  });

  it('hides capability notices when web_tools and permission_rules are true and renders install hint when uninstalled', async () => {
    const runCommand = vi.fn<(command: string) => Promise<HarnessCommandReport>>();
    render(
      <HarnessScreenShell
        overview={makePiOverview({
          installed: false,
          login: 'unknown',
          capabilities: { web_tools: true, permission_rules: true },
        })}
        plugin={piHarnessScreenPlugin}
        runCommand={runCommand}
      />,
    );

    await waitFor(() => {
      expect(screen.getByTestId('pi-harness-screen')).toBeTruthy();
    });

    expect(screen.queryByTestId('pi-capability-notices')).toBeNull();
    expect(screen.queryByTestId('pi-notice-no-web-tools')).toBeNull();
    expect(screen.queryByTestId('pi-notice-no-permission-rules')).toBeNull();
    expect(screen.queryByTestId('pi-check-billing-button')).toBeNull();
    expect(screen.getByTestId('harness-install-hint').textContent).toBe(
      'npm install -g @earendil-works/pi-coding-agent',
    );
  });
});
