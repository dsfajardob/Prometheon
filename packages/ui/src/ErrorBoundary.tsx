import { Component } from 'react';
import type { ErrorInfo, ReactElement, ReactNode } from 'react';
import { Button } from './Button';
import { Empty, EmptyContent, EmptyHeader, EmptyTitle } from './ShadcnLayout';

export interface ErrorStateProps {
  /** One sentence; a failed load says what did not load. */
  readonly title?: string | undefined;
  readonly onRetry: () => void;
  /** Quiet actions beside Try again. */
  readonly actions?: ReactNode;
  readonly children?: ReactNode;
  readonly testId?: string | undefined;
}

/** A failed load: one sentence and Try again, the only primary action. */
export function ErrorState(props: ErrorStateProps): ReactElement {
  const { title = 'This did not load.', onRetry, actions, children, testId } = props;
  return (
    <Empty testId={testId ?? 'error-state'}>
      <EmptyHeader>
        <EmptyTitle>{title}</EmptyTitle>
      </EmptyHeader>
      <EmptyContent>
        <Button variant="primary" size="sm" onClick={onRetry}>
          Try again
        </Button>
        {actions}
      </EmptyContent>
      {children}
    </Empty>
  );
}

export interface ErrorBoundaryProps {
  readonly children: ReactNode;
  /** Leaves the broken screen for Home. */
  readonly onHome: () => void;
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

  private readonly reset = (): void => {
    this.setState({ error: null, failed: false });
  };

  override render(): ReactNode {
    if (!this.state.failed) {
      return this.props.children;
    }
    const details = describeError(this.state.error);
    return (
      <ErrorState
        title="Something went wrong on this screen."
        onRetry={this.reset}
        testId={this.props.testId ?? 'error-boundary'}
        actions={
          <Button
            variant="outline"
            size="sm"
            onClick={(): void => {
              this.reset();
              this.props.onHome();
            }}
          >
            Home
          </Button>
        }
      >
        <details className="w-full max-w-lg text-left text-xs text-muted-foreground">
          <summary className="cursor-pointer">Details</summary>
          <pre className="mt-2 max-h-48 overflow-auto rounded-md bg-muted p-2 font-mono text-[11px] whitespace-pre-wrap text-foreground">
            {details}
          </pre>
          <Button
            variant="ghost"
            size="sm"
            className="mt-1"
            onClick={(): void => {
              void navigator.clipboard.writeText(details);
            }}
          >
            Copy details
          </Button>
        </details>
      </ErrorState>
    );
  }
}
