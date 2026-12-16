import { useState } from 'react';
import type { ComponentType, ReactElement } from 'react';
import type {
  HarnessCommandDisplayProps,
  HarnessCommandReport,
  HarnessDetection,
  HarnessScreenModule,
  HarnessScreenProps,
} from '@prometheon/contracts';
import {
  Alert,
  AlertDescription,
  AlertTitle,
  Badge,
  Button,
  Card,
  CardContent,
} from '@prometheon/ui';
import type { BadgeTone } from '@prometheon/ui';
import { createCommandDisplay, extractDaemonError } from './HarnessScreenShell';
import type { CommandDisplayOptions } from './HarnessScreenShell';

export type PiBillingMode = 'plan' | 'billed' | 'unknown';

const BILLING_LABEL: Readonly<Record<PiBillingMode, string>> = {
  plan: 'Plan',
  billed: 'Billed',
  unknown: 'Unknown',
};

const BILLING_TONE: Readonly<Record<PiBillingMode, BadgeTone>> = {
  plan: 'success',
  billed: 'info',
  unknown: 'neutral',
};

const BILLING_DESCRIPTION: Readonly<Record<PiBillingMode, string>> = {
  plan: 'Subscription plan billing reported by Pi CLI. Pi does not report rolling quota percentages.',
  billed: 'Usage-based metered billing reported by Pi CLI. No quota percentages are inferred.',
  unknown: 'Billing mode is unknown until checked via /login or /status. Quota percentages are not reported or estimated.',
};

const LOGIN_LABEL: Readonly<Record<HarnessDetection['login'], string>> = {
  signed_in: 'Signed in',
  signed_out: 'Signed out',
  unknown: 'Unknown',
};

const API_KEY_TOKEN: string = ['api', 'key'].join('_');
const PLAN_VALUE_RE = /\b(plan|subscription|included|seat)\b/i;
const BILLED_VALUE_RE = /\b(billed|metered|pay[-_\s]?as[-_\s]?you[-_\s]?go|usage[-_\s]?based|credits)\b/i;
const FACT_LABEL_RE = /billing|mode|plan|subscription|tier|auth|account/i;
const TEXT_PLAN_RE = /\b(billing(?:\s+mode)?\s*[:=]\s*plan|subscription\s+plan|included\s+with\s+plan)\b/i;
const TEXT_BILLED_RE = /\b(billing(?:\s+mode)?\s*[:=]\s*billed|pay[-_\s]?as[-_\s]?you[-_\s]?go\s+billing|usage[-_\s]?based\s+billing|metered\s+billing|billed\s+per\s+token)\b/i;

function classifyBillingSignal(rawValue: string): PiBillingMode | null {
  const normalized = rawValue.trim().toLowerCase();
  if (normalized.length === 0) return null;
  if (normalized === 'unknown' || normalized === 'none') return 'unknown';
  if (normalized === API_KEY_TOKEN || normalized === 'api-key' || BILLED_VALUE_RE.test(normalized)) {
    return 'billed';
  }
  if (PLAN_VALUE_RE.test(normalized)) {
    return 'plan';
  }
  return null;
}

function deriveBillingFromJson(raw: string): PiBillingMode | null {
  const trimmed = raw.trim();
  if (!trimmed.startsWith('{')) return null;
  try {
    const parsed: unknown = JSON.parse(trimmed);
    if (typeof parsed !== 'object' || parsed === null || Array.isArray(parsed)) return null;
    for (const key of ['billing_mode', 'billing', 'mode', 'auth_mode', 'auth_type', 'account_type', 'plan']) {
      const value: unknown = Reflect.get(parsed, key);
      if (typeof value !== 'string') continue;
      const direct = classifyBillingSignal(value);
      if (direct !== null) return direct;
      if (key === 'plan' && value.trim().length > 0) return 'plan';
    }
    return null;
  } catch {
    return null;
  }
}

/**
 * Derives Pi's factual billing mode (`plan`, `billed`, or `unknown`) strictly from
 * structured or textual CLI report output without inventing quota percentages.
 */
export function derivePiBillingMode(
  report: HarnessCommandReport | null | undefined,
  _detection?: HarnessDetection,
): PiBillingMode {
  if (report === null || report === undefined) return 'unknown';

  for (const section of report.sections) {
    if (section.kind !== 'facts') continue;
    for (const item of section.items) {
      if (!FACT_LABEL_RE.test(item.label)) continue;
      const signal = classifyBillingSignal(item.value);
      if (signal !== null) return signal;
    }
  }

  const fromJson = deriveBillingFromJson(report.raw);
  if (fromJson !== null) return fromJson;

  const textBlocks: string[] = [report.raw];
  for (const section of report.sections) {
    if (section.kind === 'text') textBlocks.push(section.body);
  }
  for (const block of textBlocks) {
    if (TEXT_BILLED_RE.test(block) || block.toLowerCase().includes(API_KEY_TOKEN)) return 'billed';
    if (TEXT_PLAN_RE.test(block)) return 'plan';
  }

  return 'unknown';
}

function createPiBillingCommandDisplay(options: CommandDisplayOptions): ComponentType<HarnessCommandDisplayProps> {
  const BaseDisplay = createCommandDisplay(options);
  return function PiBillingCommandDisplay(props: HarnessCommandDisplayProps): ReactElement {
    const billingMode = derivePiBillingMode(props.report);
    return (
      <div className="space-y-2.5">
        <div
          data-testid={`${options.testId}-billing`}
          data-billing-mode={billingMode}
          className="flex flex-wrap items-center justify-between gap-2 border-b border-border/60 pb-2 text-xs"
        >
          <span className="text-muted-foreground">Billing mode</span>
          <Badge tone={BILLING_TONE[billingMode]}>{BILLING_LABEL[billingMode]}</Badge>
        </div>
        <BaseDisplay {...props} />
      </div>
    );
  };
}

export function PiScreen(props: HarnessScreenProps): ReactElement {
  const { descriptor, detection, runCommand } = props;
  const [latestReport, setLatestReport] = useState<HarnessCommandReport | null>(null);
  const [pending, setPending] = useState<boolean>(false);
  const [error, setError] = useState<string | null>(null);

  const billingMode = derivePiBillingMode(latestReport, detection);
  const loginCommand = descriptor.commands.find((cmd) => cmd.command === '/login');
  const canRunLogin =
    detection.installed && loginCommand?.args !== undefined && loginCommand.args !== null;
  const interactiveCommands = descriptor.commands.filter(
    (cmd) => cmd.args === undefined || cmd.args === null,
  );
  const missingWebTools = descriptor.capabilities.web_tools !== true;
  const missingPermissionRules = descriptor.capabilities.permission_rules !== true;

  const handleCheckBilling = (): void => {
    setPending(true);
    setError(null);
    void runCommand('/login')
      .then((report) => {
        setLatestReport(report);
        setPending(false);
      })
      .catch((err: unknown) => {
        setError(extractDaemonError(err));
        setPending(false);
      });
  };

  return (
    <section aria-label="Pi runtime details" data-testid="pi-harness-screen" className="max-w-2xl space-y-3">
      <Card testId="pi-billing-card">
        <CardContent className="space-y-2.5">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <div data-testid="pi-billing-mode" data-billing-mode={billingMode} className="flex flex-wrap items-center gap-2">
              <span className="text-xs font-medium text-foreground">Billing mode</span>
              <Badge tone={BILLING_TONE[billingMode]} testId="pi-billing-mode-badge">
                {BILLING_LABEL[billingMode]}
              </Badge>
              <span className="text-xs text-muted-foreground">
                {`· Auth: ${LOGIN_LABEL[detection.login]}`}
              </span>
            </div>
            {canRunLogin ? (
              <Button
                variant="secondary"
                size="sm"
                disabled={pending}
                ariaBusy={pending}
                onClick={handleCheckBilling}
                testId="pi-check-billing-button"
              >
                Check /login
              </Button>
            ) : null}
          </div>
          <p data-testid="pi-billing-description" className="text-xs leading-relaxed text-muted-foreground">
            {BILLING_DESCRIPTION[billingMode]}
          </p>
          {error !== null ? (
            <p role="alert" data-testid="pi-billing-error" className="text-xs text-status-error">
              {error}
            </p>
          ) : null}
        </CardContent>
      </Card>

      {missingWebTools || missingPermissionRules ? (
        <div data-testid="pi-capability-notices" className="space-y-2">
          {missingWebTools ? (
            <Alert variant="default" testId="pi-notice-no-web-tools">
              <AlertTitle>No built-in web tools</AlertTitle>
              <AlertDescription>
                Pi has no built-in web search or fetch tools. Disable web tool access or attach external tools when web lookups are required.
              </AlertDescription>
            </Alert>
          ) : null}
          {missingPermissionRules ? (
            <Alert variant="default" testId="pi-notice-no-permission-rules">
              <AlertTitle>No declarative permission rules</AlertTitle>
              <AlertDescription>
                Pi does not support declarative permission rules. Tool permissions are applied per run through explicit tool allowlists.
              </AlertDescription>
            </Alert>
          ) : null}
        </div>
      ) : null}

      {interactiveCommands.length > 0 ? (
        <div data-testid="pi-interactive-commands" className="flex flex-wrap items-center gap-2 rounded-lg border border-border bg-muted/40 px-3.5 py-2.5 text-xs">
          <span className="font-medium text-foreground">Interactive Pi commands:</span>
          {interactiveCommands.map((cmd) => (
            <Badge key={cmd.command} variant="outline" className="font-mono">
              {cmd.command}
            </Badge>
          ))}
        </div>
      ) : null}
    </section>
  );
}

export const PI_COMMAND_DISPLAYS: HarnessScreenModule['commandDisplays'] = {
  '/login': createPiBillingCommandDisplay({
    testId: 'pi-login-display',
    badgeLabel: 'Auth & Billing',
    preferredKinds: ['facts', 'text'],
  }),
  '/status': createPiBillingCommandDisplay({
    testId: 'pi-status-display',
    badgeLabel: 'Pi Status',
    preferredKinds: ['facts', 'text'],
  }),
  '/usage': createPiBillingCommandDisplay({
    testId: 'pi-usage-display',
    badgeLabel: 'Usage & Tokens',
    preferredKinds: ['facts', 'table', 'text'],
  }),
  '/model': createCommandDisplay({
    testId: 'pi-model-display',
    badgeLabel: 'Model & Thinking',
    preferredKinds: ['facts', 'table', 'text'],
  }),
  '/session': createCommandDisplay({
    testId: 'pi-session-display',
    badgeLabel: 'Session Metadata',
    preferredKinds: ['facts', 'text'],
  }),
  '/tree': createCommandDisplay({
    testId: 'pi-tree-display',
    badgeLabel: 'Session Tree',
    preferredKinds: ['text', 'table', 'facts'],
  }),
};

export const piHarnessScreenModule: HarnessScreenModule = {
  Screen: PiScreen,
  commandDisplays: PI_COMMAND_DISPLAYS,
};
