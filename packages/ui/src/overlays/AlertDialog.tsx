import type { ReactElement } from 'react';
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from './Dialog';
import type { DialogContentProps, DialogProps, DialogSectionProps } from './Dialog';

export function AlertDialog(props: DialogProps): ReactElement | null {
  return <Dialog {...props} />;
}

/** A destructive confirmation: `DialogContent` marks it guarded (§4.3) for its role. */
export function AlertDialogContent(
  props: Omit<DialogContentProps, 'role' | 'showCloseButton'>,
): ReactElement {
  return <DialogContent {...props} role="alertdialog" showCloseButton={false} />;
}

export const AlertDialogHeader: (props: DialogSectionProps) => ReactElement =
  DialogHeader;
export const AlertDialogTitle: (props: DialogSectionProps) => ReactElement =
  DialogTitle;
export const AlertDialogDescription: (
  props: DialogSectionProps,
) => ReactElement = DialogDescription;
export const AlertDialogFooter: (props: DialogSectionProps) => ReactElement =
  DialogFooter;
