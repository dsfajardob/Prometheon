import { FitAddon } from '@xterm/addon-fit';
import { Terminal } from '@xterm/xterm';
import type { ITheme } from '@xterm/xterm';
import { ArrowDown, Check, Copy } from 'lucide-react';
import { useCallback, useEffect, useRef, useState } from 'react';
import type { ReactElement, UIEvent } from 'react';
import type { LogLineEntry, LogStream, NodeId } from '@prometheon/contracts';
import { Badge, Button, toast, useI18n, useTheme } from '@prometheon/ui';
import type { ResolvedTheme } from '@prometheon/ui';

export interface XtermLogViewerProps {
  readonly nodeId: NodeId;
  readonly logs: readonly LogLineEntry[];
  readonly testId?: string;
}

const ANSI_RED = '\x1b[31m';
const ANSI_CYAN = '\x1b[36m';
const ANSI_RESET = '\x1b[0m';
const BOTTOM_PIN_THRESHOLD_PX = 24;

function ensureTrailingNewline(text: string): string {
  if (text.endsWith('\n') || text.endsWith('\r')) {
    return text;
  }
  return `${text}\n`;
}

export function buildTerminalPalette(theme: ResolvedTheme): ITheme {
  switch (theme) {
    case 'light':
      return {
        background: 'rgb(240, 242, 245)',
        foreground: 'rgb(17, 19, 24)',
        cursor: 'rgb(240, 242, 245)',
        cursorAccent: 'rgb(240, 242, 245)',
        selectionBackground: 'rgba(37, 99, 235, 0.2)',
        red: 'rgb(190, 18, 60)',
        brightRed: 'rgb(225, 29, 72)',
        green: 'rgb(5, 122, 85)',
        brightGreen: 'rgb(16, 185, 129)',
        yellow: 'rgb(180, 83, 9)',
        brightYellow: 'rgb(217, 119, 6)',
        cyan: 'rgb(3, 105, 161)',
        brightCyan: 'rgb(2, 132, 199)',
      };
    case 'dark':
      return {
        background: 'rgb(12, 14, 19)',
        foreground: 'rgb(241, 243, 247)',
        cursor: 'rgb(12, 14, 19)',
        cursorAccent: 'rgb(12, 14, 19)',
        selectionBackground: 'rgba(56, 189, 248, 0.24)',
        red: 'rgb(251, 113, 133)',
        brightRed: 'rgb(253, 164, 175)',
        green: 'rgb(52, 211, 153)',
        brightGreen: 'rgb(110, 231, 183)',
        yellow: 'rgb(251, 191, 36)',
        brightYellow: 'rgb(252, 211, 77)',
        cyan: 'rgb(56, 189, 248)',
        brightCyan: 'rgb(125, 211, 252)',
      };
    default:
      return theme satisfies never;
  }
}

export function formatLogChunkForXterm(entry: LogLineEntry): string {
  const line = ensureTrailingNewline(entry.text);
  switch (entry.stream) {
    case 'Stdout':
      return line;
    case 'Stderr':
      return `${ANSI_RED}${line}${ANSI_RESET}`;
    case 'System':
      return `${ANSI_CYAN}${line}${ANSI_RESET}`;
    default:
      return entry.stream satisfies never;
  }
}

export function formatLogsForClipboard(logs: readonly LogLineEntry[]): string {
  return logs
    .map((entry) => {
      const cleanLine = entry.text.replace(/[\r\n]+$/, '');
      switch (entry.stream) {
        case 'Stdout':
          return cleanLine;
        case 'Stderr':
        case 'System':
          return `[${entry.stream.toUpperCase()}] ${cleanLine}`;
        default:
          return entry.stream satisfies never;
      }
    })
    .join('\n');
}

function getStreamFallbackClass(stream: LogStream): string {
  switch (stream) {
    case 'Stdout':
      return 'text-foreground';
    case 'Stderr':
      return 'text-status-error';
    case 'System':
      return 'text-status-running';
    default:
      return stream satisfies never;
  }
}

function buildLogLineKey(entry: LogLineEntry, index: number): string {
  return `${String(entry.timestampUnixMs)}:${entry.stream}:${String(index)}`;
}

function isNearBottom(element: HTMLElement): boolean {
  const distance =
    element.scrollHeight - element.scrollTop - element.clientHeight;
  return distance <= BOTTOM_PIN_THRESHOLD_PX;
}

function scrollElementToBottom(element: HTMLElement): void {
  const targetTop = Math.max(0, element.scrollHeight - element.clientHeight);
  element.scrollTop = targetTop;
}

/**
 * The log terminal is read-only: it keeps no key that moves focus or closes a drawer. Tab and
 * Shift+Tab go on to the next control and Esc reaches the drawer, as everywhere else.
 */
export function terminalTakesKey(event: Pick<KeyboardEvent, 'key'>): boolean {
  return event.key !== 'Tab' && event.key !== 'Escape';
}

export function XtermLogViewer(props: XtermLogViewerProps): ReactElement {
  const { nodeId, logs, testId } = props;
  const { resolvedTheme } = useTheme();
  const { t } = useI18n();

  const containerRef = useRef<HTMLDivElement | null>(null);
  const fallbackPreRef = useRef<HTMLPreElement | null>(null);
  const terminalRef = useRef<Terminal | null>(null);
  const mountedNodeIdRef = useRef<NodeId | null>(null);
  const writtenCountRef = useRef<number>(0);
  const firstEntryRef = useRef<LogLineEntry | undefined>(undefined);
  const resolvedThemeRef = useRef<ResolvedTheme>(resolvedTheme);
  const logsRef = useRef<readonly LogLineEntry[]>(logs);
  const copyTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);

  const [xtermFallback, setXtermFallback] = useState<boolean>(false);
  const [pinState, setPinState] = useState<{
    readonly nodeId: NodeId;
    readonly pinned: boolean;
  }>({ nodeId, pinned: true });
  const [copiedState, setCopiedState] = useState<{
    readonly nodeId: NodeId;
    readonly copied: boolean;
  }>({ nodeId, copied: false });

  const pinnedToBottom = pinState.nodeId === nodeId ? pinState.pinned : true;
  const copied = copiedState.nodeId === nodeId ? copiedState.copied : false;
  const pinnedToBottomRef = useRef<boolean>(pinnedToBottom);

  useEffect(() => {
    resolvedThemeRef.current = resolvedTheme;
  }, [resolvedTheme]);

  useEffect(() => {
    logsRef.current = logs;
  }, [logs]);

  useEffect(() => {
    pinnedToBottomRef.current = pinnedToBottom;
  }, [pinnedToBottom]);

  useEffect(() => {
    return (): void => {
      if (copyTimerRef.current !== null) {
        clearTimeout(copyTimerRef.current);
      }
    };
  }, []);

  const syncPinFromElement = useCallback(
    (element: HTMLElement): void => {
      const nextPinned = isNearBottom(element);
      pinnedToBottomRef.current = nextPinned;
      setPinState((prev) => {
        const currentPinned = prev.nodeId === nodeId ? prev.pinned : true;
        if (prev.nodeId === nodeId && currentPinned === nextPinned) {
          return prev;
        }
        return { nodeId, pinned: nextPinned };
      });
    },
    [nodeId],
  );

  // Lifecycle effect: creates a DOM-rendered xterm Terminal (ZERO WebGL) per selected nodeId
  // and cleanly disposes all instances and observers on unmount or nodeId change.
  useEffect(() => {
    if (xtermFallback) {
      return undefined;
    }

    const container = containerRef.current;
    if (container === null) {
      return undefined;
    }

    let terminal: Terminal | null = null;
    let resizeObserver: ResizeObserver | null = null;
    let viewportElement: HTMLElement | null = null;
    let cancelled = false;

    const handleXtermViewportScroll = (): void => {
      if (viewportElement !== null) {
        syncPinFromElement(viewportElement);
      }
    };

    const rafId = requestAnimationFrame(() => {
      if (cancelled) {
        return;
      }
      try {
        const nextTerminal = new Terminal({
          disableStdin: true,
          convertEol: true,
          cursorBlink: false,
          cols: 80,
          rows: 16,
          fontSize: 12,
          lineHeight: 1.35,
          fontFamily:
            'ui-monospace, SFMono-Regular, Menlo, Monaco, Consolas, "Liberation Mono", "Courier New", monospace',
          scrollback: 5000,
          theme: buildTerminalPalette(resolvedThemeRef.current),
        });
        terminal = nextTerminal;

        nextTerminal.attachCustomKeyEventHandler(terminalTakesKey);
        const fitAddon = new FitAddon();
        nextTerminal.loadAddon(fitAddon);
        nextTerminal.open(container);

        viewportElement = container.querySelector<HTMLElement>('.xterm-viewport');
        if (viewportElement !== null) {
          viewportElement.addEventListener('scroll', handleXtermViewportScroll, {
            passive: true,
          });
        }

        try {
          fitAddon.fit();
        } catch {
          // Headless DOM layouts may lack computed box dimensions.
        }

        if (typeof ResizeObserver !== 'undefined') {
          resizeObserver = new ResizeObserver(() => {
            try {
              fitAddon.fit();
            } catch {
              // Ignore fit failures when container is detached or headless.
            }
          });
          resizeObserver.observe(container);
        }

        terminalRef.current = nextTerminal;
        mountedNodeIdRef.current = nodeId;
        writtenCountRef.current = 0;
        firstEntryRef.current = undefined;
        pinnedToBottomRef.current = true;

        const pendingLogs = logsRef.current;
        for (let idx = 0; idx < pendingLogs.length; idx += 1) {
          const entry = pendingLogs[idx];
          if (entry !== undefined) {
            nextTerminal.write(formatLogChunkForXterm(entry));
          }
        }
        writtenCountRef.current = pendingLogs.length;
        firstEntryRef.current = pendingLogs[0];
        if (pendingLogs.length > 0) {
          try {
            nextTerminal.scrollToBottom();
          } catch {
            // Ignore headless scrollToBottom failures.
          }
          if (viewportElement !== null) {
            scrollElementToBottom(viewportElement);
          }
        }
      } catch {
        if (viewportElement !== null) {
          viewportElement.removeEventListener(
            'scroll',
            handleXtermViewportScroll,
          );
        }
        if (terminal !== null) {
          const failedTerminal = terminal;
          terminal = null;
          setTimeout(() => {
            try {
              failedTerminal.dispose();
            } catch {
              // Ignore disposal errors after failed open.
            }
          }, 0);
        }
        terminalRef.current = null;
        mountedNodeIdRef.current = null;
        writtenCountRef.current = 0;
        firstEntryRef.current = undefined;
        if (!cancelled) {
          setXtermFallback(true);
        }
      }
    });

    return (): void => {
      cancelled = true;
      cancelAnimationFrame(rafId);
      if (viewportElement !== null) {
        viewportElement.removeEventListener(
          'scroll',
          handleXtermViewportScroll,
        );
      }
      if (resizeObserver !== null) {
        resizeObserver.disconnect();
      }
      terminalRef.current = null;
      mountedNodeIdRef.current = null;
      writtenCountRef.current = 0;
      firstEntryRef.current = undefined;
      container.replaceChildren();
      if (terminal !== null) {
        const disposable = terminal;
        terminal = null;
        setTimeout(() => {
          try {
            disposable.dispose();
          } catch {
            // Ignore disposal errors during headless teardown.
          }
        }, 0);
      }
    };
  }, [nodeId, syncPinFromElement, xtermFallback]);

  // Live dual-theme sync without resetting terminal scrollback.
  useEffect(() => {
    if (xtermFallback) {
      return;
    }
    const terminal = terminalRef.current;
    if (terminal !== null) {
      terminal.options.theme = buildTerminalPalette(resolvedTheme);
    }
  }, [resolvedTheme, xtermFallback]);

  // Incremental delta writer: appends only newly arrived chunks since writtenCountRef
  // and respects smart bottom-pinned auto-scroll.
  useEffect(() => {
    if (xtermFallback) {
      const preElement = fallbackPreRef.current;
      if (preElement !== null && pinnedToBottomRef.current) {
        scrollElementToBottom(preElement);
      }
      return;
    }

    const terminal = terminalRef.current;
    if (terminal === null || mountedNodeIdRef.current !== nodeId) {
      return;
    }

    const viewport =
      containerRef.current?.querySelector<HTMLElement>('.xterm-viewport') ??
      null;
    const savedScrollTop = viewport?.scrollTop ?? 0;
    const shouldStickToBottom = pinnedToBottomRef.current;

    const firstEntry = logs[0];
    const shouldReset =
      logs.length < writtenCountRef.current ||
      (writtenCountRef.current > 0 && firstEntry !== firstEntryRef.current);

    if (shouldReset) {
      try {
        terminal.reset();
      } catch {
        queueMicrotask(() => {
          setXtermFallback(true);
        });
        return;
      }
      writtenCountRef.current = 0;
      firstEntryRef.current = undefined;
    }

    for (let index = writtenCountRef.current; index < logs.length; index += 1) {
      const entry = logs[index];
      if (entry === undefined) {
        continue;
      }
      try {
        terminal.write(formatLogChunkForXterm(entry));
      } catch {
        queueMicrotask(() => {
          setXtermFallback(true);
        });
        return;
      }
    }

    writtenCountRef.current = logs.length;
    firstEntryRef.current = firstEntry;

    if (shouldStickToBottom) {
      try {
        terminal.scrollToBottom();
      } catch {
        // Ignore headless scrollToBottom failures.
      }
      if (viewport !== null) {
        scrollElementToBottom(viewport);
      }
    } else if (viewport !== null) {
      viewport.scrollTop = savedScrollTop;
    }
  }, [nodeId, logs, xtermFallback]);

  const handleFallbackScroll = (event: UIEvent<HTMLPreElement>): void => {
    syncPinFromElement(event.currentTarget);
  };

  const handleContainerScroll = (event: UIEvent<HTMLDivElement>): void => {
    if (event.target === event.currentTarget) {
      syncPinFromElement(event.currentTarget);
    }
  };

  const handleJumpToLiveTail = (): void => {
    pinnedToBottomRef.current = true;
    setPinState({ nodeId, pinned: true });

    if (xtermFallback) {
      if (fallbackPreRef.current !== null) {
        scrollElementToBottom(fallbackPreRef.current);
      }
      return;
    }

    if (terminalRef.current !== null) {
      try {
        terminalRef.current.scrollToBottom();
      } catch {
        // Ignore headless scrollToBottom errors.
      }
    }
    const viewport =
      containerRef.current?.querySelector<HTMLElement>('.xterm-viewport') ??
      null;
    if (viewport !== null) {
      scrollElementToBottom(viewport);
    } else if (containerRef.current !== null) {
      scrollElementToBottom(containerRef.current);
    }
  };

  const handleCopyLogs = (): void => {
    if (logs.length === 0) {
      return;
    }
    const formatted = formatLogsForClipboard(logs);
    if (
      typeof navigator === 'undefined' ||
      navigator.clipboard === undefined ||
      typeof navigator.clipboard.writeText !== 'function'
    ) {
      toast.error(t('xterm.noClipboard'));
      return;
    }

    void navigator.clipboard.writeText(formatted).then(
      (): void => {
        setCopiedState({ nodeId, copied: true });
        if (copyTimerRef.current !== null) {
          clearTimeout(copyTimerRef.current);
        }
        copyTimerRef.current = setTimeout(() => {
          setCopiedState((prev) =>
            prev.nodeId === nodeId ? { nodeId, copied: false } : prev,
          );
          copyTimerRef.current = null;
        }, 1800);
      },
      (): void => {
        toast.error(t('xterm.copyFailed'));
      },
    );
  };

  const lineCountLabel = t(logs.length === 1 ? 'xterm.lines.one' : 'xterm.lines.other', { count: logs.length });

  return (
    <section
      {...(testId !== undefined ? { 'data-testid': testId } : {})}
      data-resolved-theme={resolvedTheme}
      className="flex flex-col overflow-hidden rounded-lg bg-muted text-foreground"
    >
      <header className="flex items-center justify-between gap-2 px-3 pt-2.5 pb-1.5">
        <div className="flex items-center gap-2">
          <svg
            aria-hidden="true"
            viewBox="0 0 16 16"
            fill="none"
            stroke="currentColor"
            strokeWidth={1.75}
            strokeLinecap="round"
            strokeLinejoin="round"
            className="h-3.5 w-3.5 text-status-running"
          >
            <path d="M2.5 4.25L6.25 8L2.5 11.75" />
            <path d="M8.25 11.75H13.5" />
          </svg>
          <span className="text-xs font-medium text-foreground">
            {t('xterm.live')}
          </span>
        </div>
        <div className="flex items-center gap-1.5">
          {xtermFallback ? <Badge tone="neutral">{t('xterm.plain')}</Badge> : null}
          <Badge
            tone={logs.length > 0 ? 'info' : 'neutral'}
            className="tabular-nums"
          >
            {lineCountLabel}
          </Badge>
          <Button
            variant="secondary"
            size="xs"
            disabled={logs.length === 0}
            onClick={handleCopyLogs}
            ariaLabel={t('xterm.copyAria')}
            testId="xterm-copy-logs"
          >
            {copied ? (
              <Check
                className="h-3 w-3 text-status-success"
                aria-hidden="true"
              />
            ) : (
              <Copy className="h-3 w-3" aria-hidden="true" />
            )}
            <span>{t(copied ? 'xterm.copied' : 'xterm.copy')}</span>
          </Button>
        </div>
      </header>

      <div className="relative">
        {xtermFallback ? (
          <pre
            ref={fallbackPreRef}
            role="log"
            aria-live="polite"
            aria-label={t('xterm.outputFor', { node: nodeId })}
            data-testid="xterm-fallback-log"
            onScroll={handleFallbackScroll}
            className="h-72 w-full overflow-auto bg-muted p-3 font-mono text-xs leading-5 text-foreground whitespace-pre-wrap break-words"
          >
            {logs.length === 0 ? (
              <span className="text-muted-foreground">{t('xterm.empty')}</span>
            ) : (
              logs.map((entry, index) => (
                <span
                  key={buildLogLineKey(entry, index)}
                  data-stream={entry.stream}
                  className={getStreamFallbackClass(entry.stream)}
                >
                  {ensureTrailingNewline(entry.text)}
                </span>
              ))
            )}
          </pre>
        ) : (
          <>
            <div
              ref={containerRef}
              data-testid="xterm-container"
              onScroll={handleContainerScroll}
              className="h-72 w-full overflow-hidden bg-muted p-1.5 font-mono text-xs text-foreground"
            />
            {logs.length === 0 ? (
              <div className="pointer-events-none absolute inset-0 flex items-center justify-center">
                <span className="font-mono text-xs text-muted-foreground">
                  {t('xterm.empty')}
                </span>
              </div>
            ) : null}
            <div
              role="log"
              aria-live="polite"
              aria-label={t('xterm.outputFor', { node: nodeId })}
              data-testid="xterm-accessible-log"
              className="sr-only"
            >
              {logs.length === 0
                ? t('xterm.empty')
                : logs.map((entry, index) => (
                    <div
                      key={buildLogLineKey(entry, index)}
                      data-stream={entry.stream}
                    >
                      {entry.text}
                    </div>
                  ))}
            </div>
          </>
        )}

        {!pinnedToBottom && logs.length > 0 ? (
          <div className="pointer-events-none absolute inset-x-0 bottom-3 z-10 flex justify-center">
            <button
              type="button"
              data-testid="xterm-jump-live-tail"
              onClick={handleJumpToLiveTail}
              className="pointer-events-auto inline-flex items-center gap-1.5 rounded-full border border-border bg-popover px-3 py-1 text-xs font-medium shadow-pop text-popover-foreground shadow-md transition-colors hover:bg-accent hover:text-accent-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/45"
            >
              <ArrowDown className="h-3 w-3 text-primary" aria-hidden="true" />
              <span>{t('xterm.jump')}</span>
            </button>
          </div>
        ) : null}
      </div>
    </section>
  );
}
