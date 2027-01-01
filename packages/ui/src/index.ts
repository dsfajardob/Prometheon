export { AgentFigureArt, serializeAgentFigureSvg } from './AgentFigureArt';
export type { AgentFigureArtProps } from './AgentFigureArt';

export {
  exportAgentPerformanceCardPicture,
  sanitizeAgentCardFilename,
  serializeAgentPerformanceCardSvg,
  triggerBlobDownload,
} from './agentCardExport';
export type {
  AgentCardExportOptions,
  AgentCardExportResult,
} from './agentCardExport';

export { AgentPerformanceCardPreview } from './AgentPerformanceCardPreview';
export type { AgentPerformanceCardPreviewProps } from './AgentPerformanceCardPreview';

export { Badge } from './Badge';
export type { BadgeProps, BadgeTone, BadgeVariant } from './Badge';

export { Button } from './Button';
export { AgentAvatarUrlsContext, agentAvatarSrc, useAgentAvatarUrls } from './agentAvatar';
export type { AgentAvatarSource, AgentAvatarUrls } from './agentAvatar';
export { PictureThumbnails, TextWithPictures, casPictureHash, splitPictureLines } from './CasPictureText';
export type { PictureTextPart, TextWithPicturesProps } from './CasPictureText';
export { VirtualList, groupByMonth } from './VirtualList';
export type { VirtualListProps } from './VirtualList';
export type { ButtonProps, ButtonSize, ButtonVariant } from './Button';

export {
  FIELD_CLASS,
  cn,
  isDialogOpen,
  isEditableElementFocused,
  joinClassNames,
} from './classNames';
export type { ClassValue } from './classNames';

export {
  DataFieldsEditor,
  dataFieldTypeLabel,
  formatDataFieldsMark,
} from './DataFieldsEditor';
export type {
  DataFieldsEditorProps,
  DataFieldsMarkInfo,
} from './DataFieldsEditor';

export { DrawerShell } from './DrawerShell';
export type { DrawerShellProps } from './DrawerShell';
export { DRAWER_HOST_CLASS, DrawerHostContext, DrawerLayer } from './DrawerLayer';
export type { DrawerLayerProps } from './DrawerLayer';

export { LiveAnnouncer, announce, useAnnounceTransition } from './LiveAnnouncer';
export { SkipToContentLink, MAIN_CONTENT_ID } from './SkipToContentLink';
export { trapTab, useFocusReturn } from './focusTrap';

export { FlipCard, type FlipCardFaceAttributes, type FlipCardProps } from './FlipCard';
export { ErrorBanner } from './ErrorBanner';
export { FailureNotice, FailureReasonLine, failureNextText } from './FailureNotice';
export type { FailureNoticeProps, FailureReasonLineProps } from './FailureNotice';
export type { ErrorBannerProps } from './ErrorBanner';

export { ErrorBoundary, ErrorState } from './ErrorBoundary';
export type { ErrorBoundaryProps, ErrorStateProps } from './ErrorBoundary';

export { FieldErrorText } from './FieldErrorText';
export type { FieldErrorTextProps } from './FieldErrorText';

export { codeLatencyState, codeLatencyText, codeRoundsLeftMs, formatAboutDuration, formatElapsedClock } from './codeLatency';
export type { CodeLatencyFacts, CodeLatencyOptions, CodeLatencyState } from './codeLatency';
export { CODE_RUNNERS, codeProgramFile, codeRunnerLabel, effectiveCodeRunner } from './codeProgramWords';
export { useLiveClock } from './useLiveClock';

export { FolderPickerModal } from './FolderPickerModal';
export type {
  CreateFolderOptions,
  FolderPickerModalProps,
} from './FolderPickerModal';

export { IdenticonAvatar, computeIdenticonCells } from './IdenticonAvatar';
export type {
  IdenticonAvatarProps,
  IdenticonCellsResult,
} from './IdenticonAvatar';

export { NativeSelect } from './NativeSelect';
export type {
  NativeSelectOption,
  NativeSelectProps,
} from './NativeSelect';

export {
  PageContainer,
  PageHeader,
  SectionHeading,
  StatTile,
} from './PageLayout';
export type {
  PageContainerProps,
  PageContainerWidth,
  PageHeaderProps,
  SectionHeadingProps,
  StatTileProps,
  StatTileTone,
} from './PageLayout';

export { Panel } from './Panel';
export type { PanelProps } from './Panel';

export { PortPill } from './PortPill';
export type { PortPillProps, UiPortDataType } from './PortPill';

export { RelativeTime, formatRelativeTime } from './RelativeTime';
export type { RelativeTimeProps } from './RelativeTime';

export { PromptTextarea } from './PromptTextarea';
export type { PromptTextareaProps } from './PromptTextarea';

export {
  Field,
  FieldDescription,
  FieldGroup,
  FieldLabel,
  Input,
  Select,
  SelectGroup,
  SelectItem,
  Textarea,
  ToggleGroup,
  ToggleGroupItem,
} from './ShadcnInputs';
export type {
  FieldDescriptionProps,
  FieldGroupProps,
  FieldLabelProps,
  FieldProps,
  InputProps,
  SelectGroupProps,
  SelectItemProps,
  SelectProps,
  TextareaProps,
  ToggleGroupItemProps,
  ToggleGroupProps,
} from './ShadcnInputs';

export {
  Alert,
  AlertDescription,
  AlertTitle,
  Card,
  CardContent,
  CardDescription,
  CardFooter,
  CardHeader,
  CardTitle,
  Empty,
  EmptyContent,
  EmptyDescription,
  EmptyHeader,
  EmptyMedia,
  EmptyTitle,
  Kbd,
  ResizableHandle,
  ResizablePanel,
  ResizablePanelGroup,
  ScrollArea,
  Separator,
  Skeleton,
} from './ShadcnLayout';
export type {
  AlertProps,
  CardProps,
  EmptyMediaProps,
  EmptyProps,
  KbdProps,
  ResizableHandleProps,
  ResizablePanelGroupProps,
  ResizablePanelProps,
  ScrollAreaProps,
  SeparatorProps,
  SkeletonProps,
} from './ShadcnLayout';

export {
  ActionMenu,
  AlertDialog,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
  Command,
  CommandDialog,
  CommandEmpty,
  CommandGroup,
  CommandInput,
  CommandItem,
  CommandList,
  CommandSeparator,
  CommandShortcut,
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuGroup,
  DropdownMenuItem,
  DropdownMenuLabel,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
  Popover,
  PopoverContent,
  PopoverTrigger,
  Tabs,
  TabsContent,
  TabsList,
  TabsTrigger,
  Toaster,
  Tooltip,
  TooltipContent,
  TooltipProvider,
  TooltipTrigger,
  bottomClearance,
  clearToasts,
  dismissToast,
  toast,
  useBottomClearance,
} from './ShadcnOverlays';
export type {
  ActionMenuProps,
  CommandDialogProps,
  CommandGroupProps,
  CommandInputProps,
  CommandItemProps,
  CommandProps,
  DialogContentProps,
  DialogProps,
  DialogSectionProps,
  DropdownMenuItemProps,
  PopoverContentProps,
  PopoverProps,
  PopoverTriggerProps,
  PopoverTriggerVariant,
  TabsContentProps,
  TabsListProps,
  TabsProps,
  TabsTriggerProps,
  ToastAction,
  ToastApi,
  ToastEntry,
  ToastOptions,
  ToastTone,
  TooltipContentProps,
  TooltipProps,
  TooltipProviderProps,
} from './ShadcnOverlays';

export {
  NodeStatusBadge,
  QuotaStatusBadge,
  RunStatusBadge,
  STATUS_GLYPH_FAMILIES,
  STATUS_SHAPES,
  StatusGlyph,
  StatusIndicator,
} from './StatusBadge';
export type {
  NodeStatusBadgeProps,
  QuotaStatusBadgeProps,
  RunStatusBadgeProps,
  StatusGlyphFamily,
  StatusGlyphProps,
  StatusIndicatorProps,
  StatusShape,
  UiNodeStatus,
  UiQuotaKind,
  UiRunStatus,
} from './StatusBadge';

export { SettingRow } from './SettingRow';
export type { SettingRowControlProps, SettingRowProps } from './SettingRow';

export { Switch } from './Switch';
export type { SwitchProps } from './Switch';

export { GlossaryNavigationProvider, TermHint } from './TermHint';
export type {
  GlossaryNavigate,
  GlossaryNavigationProviderProps,
  TermHintProps,
} from './TermHint';
export { GLOSSARY_TERMS, glossaryTerm, glossaryTerms } from './glossary';
export type { GlossaryTerm, GlossaryTermId } from './glossary';

export { TokenChip } from './TokenChip';
export type { TokenChipProps } from './TokenChip';

export {
  THEME_STORAGE_KEY,
  ThemeProvider,
  ThemeToggle,
  applyThemeToDocument,
  detectSystemTheme,
  getStoredThemePreference,
  resolveThemePreference,
  setThemePreference,
  subscribeTheme,
  syncThemeFromStorage,
  useTheme,
} from './theme';
export type {
  ResolvedTheme,
  ThemePreference,
  ThemeProviderProps,
  ThemeSnapshot,
  ThemeToggleProps,
  UseThemeResult,
} from './theme';
export { useInvocationRecord } from './useInvocationRecord';

export { PluginSettingsForm } from './PluginSettingsForm';
export type { PluginSettingsFormProps } from './PluginSettingsForm';

export { AttachmentHostContext, AttachmentPasteZone, PICTURE_TYPES, useAttachmentHost, withAttachmentLinks } from './AttachmentPasteZone';
export type { AttachmentHost, AttachmentPasteZoneProps, AttachmentUpload, PastedAttachment } from './AttachmentPasteZone';

export {
  ENGLISH,
  ENGLISH_CATALOG,
  ENGLISH_NAME,
  I18nProvider,
  LANGUAGE_PACK_STORAGE_KEY,
  LOCALE_STORAGE_KEY,
  LanguagePicker,
  formatCurrency,
  formatDate,
  formatDateTime,
  formatDurationShort,
  formatNumber,
  formatRelative,
  formatTime,
  getLanguagePack,
  getLocale,
  getStoredLocale,
  isLanguageTag,
  isMessageKey,
  pickBrowserLanguage,
  setLanguagePack,
  setLocale,
  subscribeLocale,
  syncLocaleFromStorage,
  translate,
  useI18n,
} from './i18n';
export type {
  ActiveLanguagePack,
  Catalog,
  DateTimeOptions,
  I18nProviderProps,
  LanguageChoice,
  LanguagePackMessages,
  LanguagePickerProps,
  Locale,
  MessageKey,
  MessageParams,
  UseI18nResult,
} from './i18n';

// The theme contract in the components: part names, protected surfaces and icons (EPC-025).
// Whole-module exports, so the tasks that fill these folders never edit this file.
export { copyText } from './clipboard';
export * from './theming';
export * from './meters';
export * from './effects';
