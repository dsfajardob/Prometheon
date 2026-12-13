import { FitAddon } from '@xterm/addon-fit';
import { Terminal } from '@xterm/xterm';
import { useEffect, useRef, useState } from 'react';
import type { ReactElement } from 'react';
import type { LogLineEntry, LogStream, NodeId } from '@prometheon/contracts';
import { Badge } from '@prometheon/ui';

export interface XtermLogViewerProps {
  readonly nodeId: NodeId;
  readonly logs: readonly LogLineEntry[];
  readonly testId?: string;
}

const ANSI_RED = '\x1b[31m';
const ANSI_CYAN = '\x1b[36m';
const ANSI_RESET = '\x1b[0m';

function ensureTrailingNewline(text: string): string {
  if (text.endsWith('\n') || text.endsWith('\r')) {
    return text;
  }
  return `${text}\n`;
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

function getStreamFallbackClass(stream: LogStream): string {
  switch (stream) {
    case 'Stdout':
      return 'text-slate-200';
    case 'Stderr':
      return 'text-rose-400';
    case 'System':
      return 'text-cyan-300';
    default:
      return stream satisfies never;
  }
}

function buildLogLineKey(entry: LogLineEntry, index: number): string {
  return `${String(entry.timestampUnixMs)}:${entry.stream}:${String(index)}`;
}

export function XtermLogViewer(props: XtermLogViewerProps): ReactElement {
  const { nodeId, logs, testId } = props;

  const containerRef = useRef<HTMLDivElement | null>(null);
  const terminalRef = useRef<Terminal | null>(null);
  const mountedNodeIdRef = useRef<NodeId | null>(null);
  const writtenCountRef = useRef<number>(0);
  const firstEntryRef = useRef<LogLineEntry | undefined>(undefined);
  const [xtermFallback, setXtermFallback] = useState<boolean>(false);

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
    let cancelled = false;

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
        theme: {
          background: '#020617',
          foreground: '#e2e8f0',
          cursor: '#020617',
          selectionBackground: 'rgba(56, 189, 248, 0.25)',
          red: '#fb7185',
          brightRed: '#fda4af',
          cyan: '#22d3ee',
          brightCyan: '#67e8f9',
        },
      });
      terminal = nextTerminal;

      const fitAddon = new FitAddon();
      nextTerminal.loadAddon(fitAddon);
      nextTerminal.open(container);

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
    } catch {
      if (terminal !== null) {
        try {
          terminal.dispose();
        } catch {
          // Ignore disposal errors after failed open.
        }
      }
      terminalRef.current = null;
      mountedNodeIdRef.current = null;
      writtenCountRef.current = 0;
      firstEntryRef.current = undefined;
      queueMicrotask(() => {
        if (!cancelled) {
          setXtermFallback(true);
        }
      });
      return (): void => {
        cancelled = true;
      };
    }

    return (): void => {
      cancelled = true;
      if (resizeObserver !== null) {
        resizeObserver.disconnect();
      }
      terminalRef.current = null;
      mountedNodeIdRef.current = null;
      writtenCountRef.current = 0;
      firstEntryRef.current = undefined;
      if (terminal !== null) {
        try {
          terminal.dispose();
        } catch {
          // Ignore disposal errors during headless teardown.
        }
      }
    };
  }, [nodeId, xtermFallback]);

  // Incremental delta writer: appends only newly arrived chunks since writtenCountRef.
  useEffect(() => {
    if (xtermFallback) {
      return;
    }
    const terminal = terminalRef.current;
    if (terminal === null || mountedNodeIdRef.current !== nodeId) {
      return;
    }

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
  }, [nodeId, logs, xtermFallback]);

  const lineCountLabel = `${String(logs.length)} ${logs.length === 1 ? 'line' : 'lines'}`;

  return (
    <section
      {...(testId !== undefined ? { 'data-testid': testId } : {})}
      className="flex flex-col overflow-hidden rounded-lg border border-slate-800 bg-slate-950"
    >
      <header className="flex items-center justify-between gap-2 border-b border-slate-800/90 bg-slate-900/70 px-3 py-2">
        <div className="flex items-center gap-2">
          <svg
            aria-hidden="true"
            viewBox="0 0 16 16"
            fill="none"
            stroke="currentColor"
            strokeWidth={1.75}
            strokeLinecap="round"
            strokeLinejoin="round"
            className="h-3.5 w-3.5 text-cyan-400"
          >
            <path d="M2.5 4.25L6.25 8L2.5 11.75" />
            <path d="M8.25 11.75H13.5" />
          </svg>
          <span className="text-[11px] font-semibold uppercase tracking-wider text-slate-300">
            Live Terminal
          </span>
        </div>
        <div className="flex items-center gap-1.5">
          <Badge tone="neutral">
            {xtermFallback ? 'Plain-text view' : 'DOM Renderer'}
          </Badge>
          <Badge tone={logs.length > 0 ? 'info' : 'neutral'}>
            {lineCountLabel}
          </Badge>
        </div>
      </header>

      {xtermFallback ? (
        <pre
          role="log"
          aria-live="polite"
          aria-label={`Live log output for ${nodeId}`}
          data-testid="xterm-fallback-log"
          className="h-72 w-full overflow-auto bg-slate-950 p-3 font-mono text-xs leading-5 whitespace-pre-wrap break-words"
        >
          {logs.length === 0 ? (
            <span className="text-slate-500">No log output yet.</span>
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
        <div className="relative">
          <div
            ref={containerRef}
            data-testid="xterm-container"
            className="h-72 w-full overflow-hidden bg-slate-950 p-1.5 font-mono text-xs"
          />
          {logs.length === 0 ? (
            <div className="pointer-events-none absolute inset-0 flex items-center justify-center">
              <span className="font-mono text-xs text-slate-500">
                No log output yet.
              </span>
            </div>
          ) : null}
          <div
            role="log"
            aria-live="polite"
            aria-label={`Live log output for ${nodeId}`}
            data-testid="xterm-accessible-log"
            className="sr-only"
          >
            {logs.length === 0
              ? 'No log output yet.'
              : logs.map((entry, index) => (
                  <div
                    key={buildLogLineKey(entry, index)}
                    data-stream={entry.stream}
                  >
                    {entry.text}
                  </div>
                ))}
          </div>
        </div>
      )}
    </section>
  );
}
