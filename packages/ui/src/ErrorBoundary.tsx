import { Component } from 'react';
import type { ErrorInfo, ReactElement, ReactNode } from 'react';
import { Button } from './Button';
import { copyText } from './clipboard';
import { getLocale, translate, useI18n } from './i18n';
import { Empty, EmptyContent, EmptyHeader, EmptyTitle } from './ShadcnLayout';
import { Protected } from './theming/Protected';
import { part } from './theming/part';

export interface ErrorStateProps {
  /** One sentence; a failed load says what did not load. */
  readonly title?: string | undefined;
  readonly onRetry: () => void;
  /** Quiet actions beside Try again. */
  readonly actions?: ReactNode;
  /** It stands for a whole page: its sentence is the page's one `h1`. */
  readonly page?: boolean | undefined;
  readonly children?: ReactNode;
  readonly testId?: string | undefined;
}

/**
 * A failed load: one sentence and Try again, the only primary action. Guarded (§4.3), and so is the
 * crash screen of `ErrorBoundary`, which is one. `Empty` is a component, so the mark is a box-less
 * wrapper: free of layout where these stand (the flex column of the page, a block region, a panel),
 * not in a `space-y-*` or `divide-y` parent.
 */
export function ErrorState(props: ErrorStateProps): ReactElement {
  const { t } = useI18n();
  const { title = t('ui.error.didNotLoad'), onRetry, actions, page = false, children, testId } = props;
  return (
    <Protected level="guarded" as="div">
      <Empty testId={testId ?? 'error-state'}>
        <EmptyHeader>
          {page ? <h1 className="text-sm font-semibold tracking-tight text-foreground">{title}</h1> : <EmptyTitle>{title}</EmptyTitle>}
        </EmptyHeader>
        <EmptyContent>
          <Button variant="primary" size="sm" onClick={onRetry}>
            {t('ui.error.tryAgain')}
          </Button>
          {actions}
        </EmptyContent>
        {children}
      </Empty>
    </Protected>
  );
}

export interface ErrorBoundaryProps {
  readonly children: ReactNode;
  /** Leaves the broken screen for Home. */
  readonly onHome: () => void;
  /** In place of Home: the way out of a part of a screen (a panel's "Close panel"). */
  readonly secondary?: { readonly label: string; readonly onClick: () => void } | undefined;
  /** The one sentence; a page's by default. */
  readonly title?: string | undefined;
  /** It stands for a whole page: its sentence is the page's `h1`. */
  readonly page?: boolean | undefined;
  /** What is open in it (a page and the id of its session, project or flow): when it changes, a crash is let go. */
  readonly resetKey?: string | undefined;
  readonly testId?: string | undefined;
}

interface ErrorBoundaryState {
  readonly error: unknown;
  readonly failed: boolean;
}

function describeError(error: unknown): string {
  if (error instanceof Error) {
    return error.stack ?? `${error.name}: ${error.message}`;
  }
  return String(error);
}

/**
 * Catches a crash below it and shows one sentence with Try again, Home and
 * copyable details. The error goes to the console only: nothing is sent anywhere.
 */
export class ErrorBoundary extends Component<ErrorBoundaryProps, ErrorBoundaryState> {
  override state: ErrorBoundaryState = { error: null, failed: false };

  static getDerivedStateFromError(error: unknown): ErrorBoundaryState {
    return { error, failed: true };
  }

  override componentDidCatch(error: unknown, info: ErrorInfo): void {
    console.error('Prometheon screen crashed', error, info.componentStack);
  }

  override componentDidUpdate(previous: ErrorBoundaryProps): void {
    if (this.state.failed && previous.resetKey !== this.props.resetKey) this.reset();
  }

  private readonly reset = (): void => {
    this.setState({ error: null, failed: false });
  };

  override render(): ReactNode {
    if (!this.state.failed) {
      return this.props.children;
    }
    const details = describeError(this.state.error);
    const { secondary, onHome } = this.props;
    // A class has no hooks: the crash screen reads the language once, as it is drawn.
    const locale = getLocale();
    return (
      <ErrorState
        title={this.props.title ?? translate(locale, 'ui.error.crashed')}
        page={this.props.page}
        onRetry={this.reset}
        testId={this.props.testId ?? 'error-boundary'}
        actions={
          <Button
            variant="outline"
            size="sm"
            onClick={(): void => {
              this.reset();
              (secondary?.onClick ?? onHome)();
            }}
          >
            {secondary?.label ?? translate(locale, 'ui.error.home')}
          </Button>
        }
      >
        <details className="w-full max-w-lg text-left text-xs text-muted-foreground">
          <summary className="cursor-pointer">{translate(locale, 'ui.error.details')}</summary>
          <pre {...part('code')} className="mt-2 max-h-48 overflow-auto rounded-md bg-muted p-2 font-mono text-2xs whitespace-pre-wrap text-foreground">
            {details}
          </pre>
          <Button
            variant="ghost"
            size="sm"
            className="mt-1"
            onClick={(): void => {
              void copyText(details);
            }}
          >
            {translate(locale, 'ui.error.copyDetails')}
          </Button>
        </details>
      </ErrorState>
    );
  }
}
