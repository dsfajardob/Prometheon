import { createContext, useContext } from 'react';
import type { ReactElement, ReactNode, Ref } from 'react';
import {
  Activity,
  AlertCircle,
  AlertTriangle,
  AppWindow,
  Archive,
  ArchiveRestore,
  ArrowDown,
  ArrowDownRight,
  ArrowLeft,
  ArrowLeftRight,
  ArrowRight,
  ArrowUp,
  ArrowUpRight,
  AudioLines,
  Ban,
  BookA,
  BookOpen,
  Bot,
  Box,
  Braces,
  Check,
  CheckCircle2,
  ChevronDown,
  ChevronLeft,
  ChevronRight,
  ChevronUp,
  Clock,
  Code2,
  Copy,
  CornerDownLeft,
  CornerDownRight,
  CornerUpLeft,
  Cpu,
  Database,
  Diamond,
  Download,
  ExternalLink,
  Eye,
  EyeOff,
  FileArchive,
  FileCode2,
  FileInput,
  FileText,
  FileUp,
  Film,
  Flag,
  Flame,
  FlaskConical,
  FoldVertical,
  Folder,
  FolderGit2,
  FolderOpen,
  FolderOutput,
  FolderPlus,
  Gauge,
  GitBranch,
  GitCommitHorizontal,
  GitCompare,
  GitFork,
  GripVertical,
  Hand,
  HardDrive,
  HelpCircle,
  History,
  Home,
  Hourglass,
  ImageIcon,
  Inbox,
  Info,
  Kanban,
  Layers,
  LayoutDashboard,
  LayoutGrid,
  Link2,
  List,
  Lock,
  Maximize2,
  MessageCircle,
  MessageCircleQuestionMark,
  MessageSquare,
  MessageSquareText,
  Minimize2,
  Minus,
  Monitor,
  Moon,
  Network,
  OctagonX,
  Package,
  Palette,
  PanelLeftClose,
  PanelLeftOpen,
  Paperclip,
  Pause,
  PauseCircle,
  Pencil,
  Pin,
  PinOff,
  Play,
  Plus,
  Power,
  Puzzle,
  Redo2,
  RefreshCw,
  Repeat,
  RotateCcw,
  RotateCw,
  Save,
  ScrollText,
  Search,
  Send,
  Settings,
  Share2,
  ShieldAlert,
  ShieldCheck,
  SlidersHorizontal,
  Sparkles,
  Square,
  Stethoscope,
  Sun,
  Terminal,
  Timer,
  Trash2,
  Type,
  Undo2,
  UnfoldVertical,
  Unlock,
  Upload,
  User,
  Workflow,
  X,
  XCircle,
  Zap,
  ZoomIn,
  ZoomOut,
} from 'lucide-react';
import type { LucideIcon, LucideProps } from 'lucide-react';
import type { ThemeIconContext, ThemeIconName, Value } from '@prometheon/contracts';
import { useProtectedLevel } from './protectedContext';
import { useThemeRuntime } from './runtime';

/**
 * The built-in drawing of every icon name of the contract: the `lucide-react` icon the UI uses
 * under that name (an alias spelling such as `CircleAlert` is the same component). Typed by
 * the contract, so a name added to it does not compile until it has a drawing here.
 */
const BUILTIN_ICONS: Readonly<Record<ThemeIconName, LucideIcon>> = {
  activity: Activity,
  'alert-circle': AlertCircle,
  'alert-triangle': AlertTriangle,
  'app-window': AppWindow,
  archive: Archive,
  'archive-restore': ArchiveRestore,
  'arrow-down': ArrowDown,
  'arrow-down-right': ArrowDownRight,
  'arrow-left': ArrowLeft,
  'arrow-left-right': ArrowLeftRight,
  'arrow-right': ArrowRight,
  'arrow-up': ArrowUp,
  'arrow-up-right': ArrowUpRight,
  'audio-lines': AudioLines,
  ban: Ban,
  'book-a': BookA,
  'book-open': BookOpen,
  bot: Bot,
  box: Box,
  braces: Braces,
  check: Check,
  'check-circle-2': CheckCircle2,
  'chevron-down': ChevronDown,
  'chevron-left': ChevronLeft,
  'chevron-right': ChevronRight,
  'chevron-up': ChevronUp,
  clock: Clock,
  'code-2': Code2,
  copy: Copy,
  'corner-down-left': CornerDownLeft,
  'corner-down-right': CornerDownRight,
  'corner-up-left': CornerUpLeft,
  cpu: Cpu,
  database: Database,
  diamond: Diamond,
  download: Download,
  'external-link': ExternalLink,
  eye: Eye,
  'eye-off': EyeOff,
  'file-archive': FileArchive,
  'file-code-2': FileCode2,
  'file-input': FileInput,
  'file-text': FileText,
  'file-up': FileUp,
  film: Film,
  flag: Flag,
  flame: Flame,
  'flask-conical': FlaskConical,
  'fold-vertical': FoldVertical,
  folder: Folder,
  'folder-git-2': FolderGit2,
  'folder-open': FolderOpen,
  'folder-output': FolderOutput,
  'folder-plus': FolderPlus,
  gauge: Gauge,
  'git-branch': GitBranch,
  'git-commit-horizontal': GitCommitHorizontal,
  'git-compare': GitCompare,
  'git-fork': GitFork,
  'grip-vertical': GripVertical,
  hand: Hand,
  'hard-drive': HardDrive,
  'help-circle': HelpCircle,
  history: History,
  home: Home,
  hourglass: Hourglass,
  image: ImageIcon,
  inbox: Inbox,
  info: Info,
  kanban: Kanban,
  layers: Layers,
  'layout-dashboard': LayoutDashboard,
  'layout-grid': LayoutGrid,
  'link-2': Link2,
  list: List,
  lock: Lock,
  'maximize-2': Maximize2,
  'message-circle': MessageCircle,
  'message-circle-question-mark': MessageCircleQuestionMark,
  'message-square': MessageSquare,
  'message-square-text': MessageSquareText,
  'minimize-2': Minimize2,
  minus: Minus,
  monitor: Monitor,
  moon: Moon,
  network: Network,
  'octagon-x': OctagonX,
  package: Package,
  palette: Palette,
  'panel-left-close': PanelLeftClose,
  'panel-left-open': PanelLeftOpen,
  paperclip: Paperclip,
  pause: Pause,
  'pause-circle': PauseCircle,
  pencil: Pencil,
  pin: Pin,
  'pin-off': PinOff,
  play: Play,
  plus: Plus,
  power: Power,
  puzzle: Puzzle,
  'redo-2': Redo2,
  'refresh-cw': RefreshCw,
  repeat: Repeat,
  'rotate-ccw': RotateCcw,
  'rotate-cw': RotateCw,
  save: Save,
  'scroll-text': ScrollText,
  search: Search,
  send: Send,
  settings: Settings,
  'share-2': Share2,
  'shield-alert': ShieldAlert,
  'shield-check': ShieldCheck,
  'sliders-horizontal': SlidersHorizontal,
  sparkles: Sparkles,
  square: Square,
  stethoscope: Stethoscope,
  sun: Sun,
  terminal: Terminal,
  timer: Timer,
  'trash-2': Trash2,
  type: Type,
  'undo-2': Undo2,
  'unfold-vertical': UnfoldVertical,
  unlock: Unlock,
  upload: Upload,
  user: User,
  workflow: Workflow,
  x: X,
  'x-circle': XCircle,
  zap: Zap,
  'zoom-in': ZoomIn,
  'zoom-out': ZoomOut,
};

/** The built-in icon component for a contract name. For tests and for this module only. */
export function builtinIcon(name: ThemeIconName): LucideIcon {
  return BUILTIN_ICONS[name];
}

const IconSetContext = createContext<ThemeIconContext>('default');

export interface IconContextProps {
  /** Which icon set context (`default` or `nav`) descendants draw from. */
  readonly context: ThemeIconContext;
  readonly children: ReactNode;
}

/** Sets the icon context (`default` or `nav`) for `<Icon>` elements in its subtree. */
export function IconContext(props: IconContextProps): ReactElement {
  return <IconSetContext.Provider value={props.context}>{props.children}</IconSetContext.Provider>;
}

/** Reads the nearest icon context (`default` or `nav`). */
export function useIconContext(): ThemeIconContext {
  return useContext(IconSetContext);
}

interface ResolvedThemeIcon {
  readonly grid: number;
  readonly style: 'stroke' | 'fill';
  readonly strokeWidth: number;
  readonly paths: readonly string[];
  readonly context: ThemeIconContext;
}

function isJsonRecord(value: unknown): value is Readonly<Record<string, Value>> {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

function readIconPaths(raw: unknown): readonly string[] | null {
  if (!Array.isArray(raw) || raw.length === 0) return null;
  const out: string[] = [];
  for (const item of raw) {
    if (typeof item !== 'string' || item.length === 0) return null;
    out.push(item);
  }
  return out;
}

function lookupContextIcon(
  icons: Readonly<Record<string, Value>>,
  context: ThemeIconContext,
  name: ThemeIconName,
): ResolvedThemeIcon | null {
  const rawSet = icons[context];
  if (!isJsonRecord(rawSet)) return null;
  const rawIcons = rawSet['icons'];
  if (!isJsonRecord(rawIcons)) return null;
  const paths = readIconPaths(rawIcons[name]);
  if (paths === null) return null;
  const rawGrid = rawSet['grid'];
  const grid = typeof rawGrid === 'number' && Number.isFinite(rawGrid) && rawGrid >= 12 && rawGrid <= 48 ? rawGrid : 24;
  const style = rawSet['style'] === 'fill' ? 'fill' : 'stroke';
  const rawStroke = rawSet['stroke_width'];
  const strokeWidth = typeof rawStroke === 'number' && Number.isFinite(rawStroke) && rawStroke > 0 ? rawStroke : 2;
  return { grid, style, strokeWidth, paths, context };
}

function resolveThemeIcon(
  icons: Readonly<Record<string, Value>>,
  context: ThemeIconContext,
  name: ThemeIconName,
): ResolvedThemeIcon | null {
  const exact = lookupContextIcon(icons, context, name);
  if (exact !== null) return exact;
  return context === 'default' ? null : lookupContextIcon(icons, 'default', name);
}

export interface IconProps extends Omit<LucideProps, 'ref' | 'name'> {
  /** An icon name of the theme contract. */
  readonly name: ThemeIconName;
  /** Overrides the nearest `<IconContext>` (`default` or `nav`). */
  readonly context?: ThemeIconContext | undefined;
  readonly ref?: Ref<SVGSVGElement> | undefined;
}

/**
 * Draws an icon by its contract name (C5). Reads the active (or previewed) theme's icon set for
 * the nearest `<IconContext>` (`default` or `nav`), falling back to `default` and then to the
 * built-in `lucide-react` icon. Inside a `<Protected>` surface (`locked` or `guarded`), always
 * draws the built-in icon.
 *
 * ```tsx
 * <Icon name="trash-2" className="size-3.5" />
 * ```
 */
export function Icon(props: IconProps): ReactElement {
  const runtime = useThemeRuntime();
  const protectedLevel = useProtectedLevel();
  const inheritedContext = useIconContext();
  const effectiveContext = props.context ?? inheritedContext;
  const resolved = protectedLevel === null ? resolveThemeIcon(runtime.icons, effectiveContext, props.name) : null;

  if (resolved === null) {
    const { name, context: _context, ...drawing } = props;
    const Builtin = BUILTIN_ICONS[name];
    return <Builtin {...drawing} />;
  }

  const {
    name,
    context: _context,
    size = 24,
    color = 'currentColor',
    strokeWidth: _strokeWidth,
    absoluteStrokeWidth: _absoluteStrokeWidth,
    ref,
    ...svgProps
  } = props;

  return (
    <svg
      {...(ref !== undefined ? { ref } : {})}
      xmlns="http://www.w3.org/2000/svg"
      width={size}
      height={size}
      viewBox={`0 0 ${String(resolved.grid)} ${String(resolved.grid)}`}
      fill={resolved.style === 'fill' ? color : 'none'}
      stroke={resolved.style === 'fill' ? 'none' : color}
      {...(resolved.style === 'stroke'
        ? { strokeWidth: resolved.strokeWidth, strokeLinecap: 'round' as const, strokeLinejoin: 'round' as const }
        : {})}
      data-icon={name}
      data-icon-context={resolved.context}
      {...svgProps}
    >
      {resolved.paths.map((d, index) => (
        <path key={index} d={d} />
      ))}
    </svg>
  );
}
