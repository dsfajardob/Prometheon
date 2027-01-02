// The overlay primitives, one file each in `./overlays/`. This file keeps every name they
// had here, so no importing file changes.
export { Tabs, TabsContent, TabsList, TabsTrigger } from './overlays/Tabs';
export type {
  TabsContentProps,
  TabsListProps,
  TabsProps,
  TabsTriggerProps,
} from './overlays/Tabs';

export {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from './overlays/Dialog';
export type {
  DialogContentProps,
  DialogProps,
  DialogSectionProps,
} from './overlays/Dialog';

export {
  AlertDialog,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
} from './overlays/AlertDialog';

export { Popover, PopoverContent, PopoverTrigger } from './overlays/Popover';
export type {
  PopoverContentProps,
  PopoverProps,
  PopoverTriggerProps,
  PopoverTriggerVariant,
} from './overlays/Popover';

export {
  ActionMenu,
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuGroup,
  DropdownMenuItem,
  DropdownMenuLabel,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from './overlays/DropdownMenu';
export type {
  ActionMenuProps,
  DropdownMenuItemProps,
} from './overlays/DropdownMenu';

export {
  Command,
  CommandDialog,
  CommandEmpty,
  CommandGroup,
  CommandInput,
  CommandItem,
  CommandList,
  CommandSeparator,
  CommandShortcut,
} from './overlays/Command';
export type {
  CommandDialogProps,
  CommandGroupProps,
  CommandInputProps,
  CommandItemProps,
  CommandProps,
} from './overlays/Command';

export {
  Tooltip,
  TooltipContent,
  TooltipProvider,
  TooltipTrigger,
} from './overlays/Tooltip';
export type {
  TooltipContentProps,
  TooltipProps,
  TooltipProviderProps,
} from './overlays/Tooltip';

export { Toaster, bottomClearance, clearToasts, dismissToast, toast, useBottomClearance } from './overlays/Toast';
export type {
  ToastAction,
  ToastApi,
  ToastEntry,
  ToastOptions,
  ToastTone,
} from './overlays/Toast';
