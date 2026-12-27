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
  plan: 'Signed in with an account: your plan pays. Pi does not report quota percentages.',
  billed: 'Signed in with an API key: every token is billed. No quota percentages are inferred.',
  unknown: 'Pi checks sign-in for one provider at a time. Billing shows here after /login runs with a --provider in its arguments.',
};

const LOGIN_LABEL: Readonly<Record<HarnessDetection['login'], string>> = {
  signed_in: 'Signed in',
  signed_out: 'Signed out',
  unknown: 'Unknown',
};

/** Reads the "Billing" fact the Pi harness class reports with a `/login` report. */
export function derivePiBillingMode(report: HarnessCommandReport | null | undefined): PiBillingMode {
  for (const section of report?.sections ?? []) {
    if (section.kind !== 'facts') continue;
    const fact = section.items.find((item) => item.label === 'Billing');
    if (fact?.value === 'Plan') return 'plan';
    if (fact?.value === 'Billed per token') return 'billed';
    if (fact !== undefined) return 'unknown';
  }
  return 'unknown';
}

/** `pi auth check` answers only for a named provider or model. */
function namesAuthTarget(args: readonly string[]): boolean {
  return args.some((arg) => ['--provider', '--model'].some((flag) => arg === flag || arg.startsWith(`${flag}=`)));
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

  const billingMode = derivePiBillingMode(latestReport);
  const loginArgs = descriptor.commands.find((cmd) => cmd.command === '/login')?.args ?? null;
  const canRunLogin = detection.installed && loginArgs !== null && namesAuthTarget(loginArgs);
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
    badgeLabel: 'harnessBadge.authBilling',
    preferredKinds: ['facts', 'text'],
  }),
  '/status': createPiBillingCommandDisplay({
    testId: 'pi-status-display',
    badgeLabel: 'harnessBadge.piStatus',
    preferredKinds: ['facts', 'text'],
  }),
  '/usage': createPiBillingCommandDisplay({
    testId: 'pi-usage-display',
    badgeLabel: 'harnessBadge.usageTokens',
    preferredKinds: ['facts', 'table', 'text'],
  }),
  '/model': createCommandDisplay({
    testId: 'pi-model-display',
    badgeLabel: 'harnessBadge.modelThinking',
    preferredKinds: ['facts', 'table', 'text'],
  }),
  '/session': createCommandDisplay({
    testId: 'pi-session-display',
    badgeLabel: 'harnessBadge.sessionMeta',
    preferredKinds: ['facts', 'text'],
  }),
  '/tree': createCommandDisplay({
    testId: 'pi-tree-display',
    badgeLabel: 'harnessBadge.sessionTree',
    preferredKinds: ['text', 'table', 'facts'],
  }),
};

export const piHarnessScreenModule: HarnessScreenModule = {
  Screen: PiScreen,
  commandDisplays: PI_COMMAND_DISPLAYS,
};
