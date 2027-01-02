import { FitAddon } from '@xterm/addon-fit';
import { Terminal } from '@xterm/xterm';
import type { ITheme } from '@xterm/xterm';
import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import type { CSSProperties, ReactElement, UIEvent } from 'react';
import type { LogLineEntry, LogStream, NodeId, Value } from '@prometheon/contracts';
import {
  Badge,
  Button,
  Icon,
  getThemeRuntime,
  part,
  toast,
  useEffectsLevel,
  useI18n,
  useTheme,
  useThemeRuntime,
} from '@prometheon/ui';
import type { ResolvedTheme, ThemeEffectsLevel } from '@prometheon/ui';

export interface XtermLogViewerProps {
  readonly nodeId: NodeId;
  readonly logs: readonly LogLineEntry[];
  readonly testId?: string;
  /** The words over the terminal, and whether it still grows; default "Live terminal", live. */
  readonly title?: string | undefined;
  readonly live?: boolean | undefined;
}

export type TerminalCursorStyle = 'block' | 'underline' | 'bar';

export interface ResolvedTerminalOptions {
  readonly fontFamily: string;
  readonly fontSize: number;
  readonly lineHeight: number;
  readonly cursorStyle: TerminalCursorStyle;
  readonly cursorBlink: boolean;
  readonly scheme: ResolvedTheme;
}

/** Preserves today's macOS monospace ordering under `base` (GAPS.md BASE-01). */
export const DEFAULT_TERMINAL_FONT_FAMILY: string =
  'ui-monospace, SFMono-Regular, Menlo, Monaco, Consolas, "Liberation Mono", "Courier New", monospace';
const DEFAULT_TERMINAL_FONT_SIZE = 12;
const DEFAULT_TERMINAL_LINE_HEIGHT = 1.35;
const DEFAULT_TERMINAL_CURSOR_STYLE: TerminalCursorStyle = 'block';
const DEFAULT_TERMINAL_CURSOR_BLINK = false;

const ANSI_THEME_KEYS = [
  'black',
  'red',
  'green',
  'yellow',
  'blue',
  'magenta',
  'cyan',
  'white',
  'brightBlack',
  'brightRed',
  'brightGreen',
  'brightYellow',
  'brightBlue',
  'brightMagenta',
  'brightCyan',
  'brightWhite',
] as const;

const ANSI_RED = '\x1b[31m';
const ANSI_CYAN = '\x1b[36m';
const ANSI_RESET = '\x1b[0m';
const BOTTOM_PIN_THRESHOLD_PX = 24;

function recordOf(value: Value | undefined): Readonly<Record<string, Value>> {
  return typeof value === 'object' && value !== null && !Array.isArray(value)
    ? value
    : {};
}

function pickColorString(value: Value | undefined): string | undefined {
  return typeof value === 'string' && value.length > 0 ? value : undefined;
}

function clampFinite(
  value: Value | undefined,
  min: number,
  max: number,
  fallback: number,
): number {
  if (typeof value !== 'number' || !Number.isFinite(value)) {
    return fallback;
  }
  return Math.min(max, Math.max(min, value));
}

function resolveCursorStyle(value: Value | undefined): TerminalCursorStyle {
  if (value === 'block' || value === 'bar' || value === 'underline') {
    return value;
  }
  return DEFAULT_TERMINAL_CURSOR_STYLE;
}

function readMonoFontCss(element: Element | null): string | undefined {
  if (typeof window === 'undefined' || typeof getComputedStyle !== 'function') {
    return undefined;
  }
  const target = element ?? document.documentElement;
  const raw = getComputedStyle(target).getPropertyValue('--font-mono').trim();
  return raw.length > 0 ? raw : undefined;
}

function ensureTrailingNewline(text: string): string {
  if (text.endsWith('\n') || text.endsWith('\r')) {
    return text;
  }
  return `${text}\n`;
}

function readObjectField(target: unknown, key: string): unknown {
  if (typeof target !== 'object' || target === null || !(key in target)) {
    return undefined;
  }
  return Reflect.get(target, key);
}

/**
 * Workaround for `@xterm/xterm@5.5.0`, where `CoreBrowserService` constructs
 * `_screenDprMonitor = new ScreenDprMonitor(window)` without registering it
 * for disposal, leaking one `window` `'resize'` listener and one
 * `MediaQueryList` listener per `Terminal.open()`/`dispose()` cycle.
 */
function disposeXtermTerminal(terminal: Terminal): void {
  const dprMonitor = readObjectField(
    readObjectField(readObjectField(terminal, '_core'), '_coreBrowserService'),
    '_screenDprMonitor',
  );
  try {
    terminal.dispose();
  } finally {
    if (
      typeof dprMonitor === 'object' &&
      dprMonitor !== null &&
      readObjectField(dprMonitor, '_isDisposed') !== true
    ) {
      const disposeFn = readObjectField(dprMonitor, 'dispose');
      if (typeof disposeFn === 'function') {
        try {
          Reflect.apply(disposeFn, dprMonitor, []);
        } catch {
          // Ignore disposal errors if upstream xterm internals change.
        }
      }
    }
  }
}

/** Resolves the effective terminal color mode, honouring per-mode `scheme: 'dark'`. */
export function resolveTerminalScheme(
  theme: ResolvedTheme,
  runtimeTerminal?: Readonly<Record<string, Value>>,
): ResolvedTheme {
  const source = runtimeTerminal ?? getThemeRuntime().terminal;
  const colorsByMode = recordOf(source['colors']);
  const modeColors = recordOf(colorsByMode[theme]);
  return modeColors['scheme'] === 'dark' ? 'dark' : theme;
}

/** Resolves xterm typography, cursor, blink (off under reduced effects) and scheme. */
export function resolveTerminalOptions(
  theme: ResolvedTheme,
  effectsLevel: ThemeEffectsLevel,
  runtimeTerminal?: Readonly<Record<string, Value>>,
  monoFontFallback?: string,
): ResolvedTerminalOptions {
  const source = runtimeTerminal ?? getThemeRuntime().terminal;
  const rawFont = source['font'];
  const fontFamily =
    typeof rawFont === 'string' && rawFont.trim().length > 0
      ? rawFont
      : monoFontFallback !== undefined && monoFontFallback.trim().length > 0
        ? monoFontFallback
        : DEFAULT_TERMINAL_FONT_FAMILY;
  const fontSize = clampFinite(
    source['font_size'],
    10,
    16,
    DEFAULT_TERMINAL_FONT_SIZE,
  );
  const lineHeight = clampFinite(
    source['line_height'],
    1,
    1.8,
    DEFAULT_TERMINAL_LINE_HEIGHT,
  );
  const cursorStyle = resolveCursorStyle(source['cursor']);
  const rawBlink =
    typeof source['blink'] === 'boolean'
      ? source['blink']
      : DEFAULT_TERMINAL_CURSOR_BLINK;
  const cursorBlink = effectsLevel === 'reduced' ? false : rawBlink;
  const scheme = resolveTerminalScheme(theme, source);

  return {
    fontFamily,
    fontSize,
    lineHeight,
    cursorStyle,
    cursorBlink,
    scheme,
  };
}

/** Builds an xterm `ITheme` from the active (or supplied) theme runtime's terminal palette. */
export function buildTerminalPalette(
  theme: ResolvedTheme,
  runtimeTerminal?: Readonly<Record<string, Value>>,
): ITheme {
  const source = runtimeTerminal ?? getThemeRuntime().terminal;
  const colorsByMode = recordOf(source['colors']);
  const effectiveMode = resolveTerminalScheme(theme, source);
  const modeColors = recordOf(colorsByMode[effectiveMode]);

  const background = pickColorString(modeColors['background']);
  const foreground = pickColorString(modeColors['foreground']);
  const cursor = pickColorString(modeColors['cursor']);
  const cursorAccent = background ?? cursor;
  const selectionBackground = pickColorString(modeColors['selection']);
  const ansi = Array.isArray(modeColors['ansi']) ? modeColors['ansi'] : [];

  const palette: ITheme = {
    ...(background !== undefined ? { background } : {}),
    ...(foreground !== undefined ? { foreground } : {}),
    ...(cursor !== undefined ? { cursor } : {}),
    ...(cursorAccent !== undefined ? { cursorAccent } : {}),
    ...(selectionBackground !== undefined ? { selectionBackground } : {}),
  };

  for (let i = 0; i < ANSI_THEME_KEYS.length; i += 1) {
    const key = ANSI_THEME_KEYS[i];
    const color = pickColorString(ansi[i]);
    if (key !== undefined && color !== undefined) {
      palette[key] = color;
    }
  }

  return palette;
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
  const themeRuntime = useThemeRuntime();
  const effectsLevel = useEffectsLevel();
  const { t } = useI18n();

  const containerRef = useRef<HTMLDivElement | null>(null);
  const fallbackPreRef = useRef<HTMLPreElement | null>(null);
  const terminalRef = useRef<Terminal | null>(null);
  const fitAddonRef = useRef<FitAddon | null>(null);
  const mountedNodeIdRef = useRef<NodeId | null>(null);
  const writtenCountRef = useRef<number>(0);
  const firstEntryRef = useRef<LogLineEntry | undefined>(undefined);
  const appliedMetricsRef = useRef<{
    readonly fontFamily: string;
    readonly fontSize: number;
    readonly lineHeight: number;
  } | null>(null);
  const logsRef = useRef<readonly LogLineEntry[]>(logs);
  const copyTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);

  const hasExplicitFont =
    typeof themeRuntime.terminal['font'] === 'string' &&
    themeRuntime.terminal['font'].trim().length > 0;
  const packStyleKey = `${themeRuntime.packId ?? ''}:${themeRuntime.compiledHash ?? ''}`;
  const [monoFallbackState, setMonoFallbackState] = useState<{
    readonly key: string;
    readonly font: string | undefined;
  }>({ key: '', font: undefined });
  const monoFontFallback =
    monoFallbackState.key === packStyleKey
      ? monoFallbackState.font
      : undefined;

  const terminalPalette = useMemo(
    (): ITheme => buildTerminalPalette(resolvedTheme, themeRuntime.terminal),
    [resolvedTheme, themeRuntime.terminal],
  );
  const terminalOptions = useMemo(
    (): ResolvedTerminalOptions =>
      resolveTerminalOptions(
        resolvedTheme,
        effectsLevel,
        themeRuntime.terminal,
        !themeRuntime.isBuiltin && !hasExplicitFont
          ? monoFontFallback
          : undefined,
      ),
    [
      resolvedTheme,
      effectsLevel,
      themeRuntime.isBuiltin,
      themeRuntime.terminal,
      hasExplicitFont,
      monoFontFallback,
    ],
  );

  const terminalPaletteRef = useRef<ITheme>(terminalPalette);
  const terminalOptionsRef = useRef<ResolvedTerminalOptions>(terminalOptions);
  const isBuiltinRef = useRef<boolean>(themeRuntime.isBuiltin);
  const hasExplicitFontRef = useRef<boolean>(hasExplicitFont);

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
    terminalPaletteRef.current = terminalPalette;
  }, [terminalPalette]);

  useEffect(() => {
    terminalOptionsRef.current = terminalOptions;
  }, [terminalOptions]);

  useEffect(() => {
    isBuiltinRef.current = themeRuntime.isBuiltin;
    hasExplicitFontRef.current = hasExplicitFont;
    if (themeRuntime.isBuiltin || hasExplicitFont) {
      return;
    }
    const detected = readMonoFontCss(
      containerRef.current ?? fallbackPreRef.current,
    );
    setMonoFallbackState((prev) =>
      prev.key === packStyleKey && prev.font === detected
        ? prev
        : { key: packStyleKey, font: detected },
    );
  }, [themeRuntime.isBuiltin, hasExplicitFont, packStyleKey]);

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
        const baseOpts = terminalOptionsRef.current;
        const initialFontFamily =
          !isBuiltinRef.current && !hasExplicitFontRef.current
            ? (readMonoFontCss(container) ?? baseOpts.fontFamily)
            : baseOpts.fontFamily;
        const initialOpts: ResolvedTerminalOptions =
          initialFontFamily === baseOpts.fontFamily
            ? baseOpts
            : { ...baseOpts, fontFamily: initialFontFamily };
        const nextTerminal = new Terminal({
          disableStdin: true,
          convertEol: true,
          cursorBlink: initialOpts.cursorBlink,
          cursorStyle: initialOpts.cursorStyle,
          cols: 80,
          rows: 16,
          fontSize: initialOpts.fontSize,
          lineHeight: initialOpts.lineHeight,
          fontFamily: initialOpts.fontFamily,
          scrollback: 5000,
          theme: terminalPaletteRef.current,
        });
        terminal = nextTerminal;

        nextTerminal.attachCustomKeyEventHandler(terminalTakesKey);
        const fitAddon = new FitAddon();
        fitAddonRef.current = fitAddon;
        nextTerminal.loadAddon(fitAddon);
        nextTerminal.open(container);
        appliedMetricsRef.current = {
          fontFamily: initialOpts.fontFamily,
          fontSize: initialOpts.fontSize,
          lineHeight: initialOpts.lineHeight,
        };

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
              disposeXtermTerminal(failedTerminal);
            } catch {
              // Ignore disposal errors after failed open.
            }
          }, 0);
        }
        terminalRef.current = null;
        fitAddonRef.current = null;
        appliedMetricsRef.current = null;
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
      fitAddonRef.current = null;
      appliedMetricsRef.current = null;
      mountedNodeIdRef.current = null;
      writtenCountRef.current = 0;
      firstEntryRef.current = undefined;
      container.replaceChildren();
      if (terminal !== null) {
        const disposable = terminal;
        terminal = null;
        setTimeout(() => {
          try {
            disposeXtermTerminal(disposable);
          } catch {
            // Ignore disposal errors during headless teardown.
          }
        }, 0);
      }
    };
  }, [nodeId, syncPinFromElement, xtermFallback]);

  // Live theme and option sync without resetting terminal scrollback.
  useEffect(() => {
    if (xtermFallback) {
      return;
    }
    const terminal = terminalRef.current;
    if (terminal === null) {
      return;
    }
    terminal.options.theme = terminalPalette;
    terminal.options.cursorStyle = terminalOptions.cursorStyle;
    terminal.options.cursorBlink = terminalOptions.cursorBlink;

    const prevMetrics = appliedMetricsRef.current;
    const metricsChanged =
      prevMetrics === null ||
      prevMetrics.fontFamily !== terminalOptions.fontFamily ||
      prevMetrics.fontSize !== terminalOptions.fontSize ||
      prevMetrics.lineHeight !== terminalOptions.lineHeight;

    terminal.options.fontFamily = terminalOptions.fontFamily;
    terminal.options.fontSize = terminalOptions.fontSize;
    terminal.options.lineHeight = terminalOptions.lineHeight;
    appliedMetricsRef.current = {
      fontFamily: terminalOptions.fontFamily,
      fontSize: terminalOptions.fontSize,
      lineHeight: terminalOptions.lineHeight,
    };

    if (metricsChanged && fitAddonRef.current !== null) {
      try {
        fitAddonRef.current.fit();
      } catch {
        // Ignore fit failures when container is detached or headless.
      }
    }
  }, [terminalPalette, terminalOptions, xtermFallback]);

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
  const containerStyle: CSSProperties | undefined =
    terminalPalette.background !== undefined ? { backgroundColor: terminalPalette.background } : undefined;
  const fallbackStyle: CSSProperties = {
    fontFamily: terminalOptions.fontFamily,
    fontSize: `${String(terminalOptions.fontSize)}px`,
    lineHeight: String(terminalOptions.lineHeight),
    ...(terminalPalette.background !== undefined ? { backgroundColor: terminalPalette.background } : {}),
    ...(terminalPalette.foreground !== undefined ? { color: terminalPalette.foreground } : {}),
  };

  return (
    <section
      {...part('terminal')}
      {...(testId !== undefined ? { 'data-testid': testId } : {})}
      data-resolved-theme={resolvedTheme}
      data-terminal-scheme={terminalOptions.scheme}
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
            className={props.live === false ? 'h-3.5 w-3.5 text-muted-foreground' : 'h-3.5 w-3.5 text-status-running'}
          >
            <path d="M2.5 4.25L6.25 8L2.5 11.75" />
            <path d="M8.25 11.75H13.5" />
          </svg>
          <span className="text-xs font-medium text-foreground">
            {props.title ?? t('xterm.live')}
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
              <Icon name="check"
                className="h-3 w-3 text-status-success"
                aria-hidden="true"
              />
            ) : (
              <Icon name="copy" className="h-3 w-3" aria-hidden="true" />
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
            style={fallbackStyle}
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
              style={containerStyle}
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
              {...part('button', { variant: 'secondary', size: 'xs' })}
              type="button"
              data-testid="xterm-jump-live-tail"
              onClick={handleJumpToLiveTail}
              className="pointer-events-auto inline-flex items-center gap-1.5 rounded-full border border-border bg-popover px-3 py-1 text-xs font-medium shadow-pop text-popover-foreground shadow-md transition-colors hover:bg-accent hover:text-accent-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50"
            >
              <Icon name="arrow-down" className="h-3 w-3 text-primary" aria-hidden="true" />
              <span>{t('xterm.jump')}</span>
            </button>
          </div>
        ) : null}
      </div>
    </section>
  );
}
