import type { FormEvent, KeyboardEvent, MouseEvent, ReactElement, SyntheticEvent } from 'react';
import { cn } from '../classNames';
import { useArmedConfirm } from '../theming/Protected';
import { useRawCssActive, useSuspendRawCss } from '../theming/runtime';
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
} from './Dialog';
import type { DialogContentProps, DialogProps, DialogSectionProps } from './Dialog';

const CONFIRM_VARIANTS: ReadonlySet<string> = new Set(['danger', 'primary']);
const SAFE_VARIANTS: ReadonlySet<string> = new Set(['secondary', 'ghost', 'outline', 'link']);

/** Identifies confirming buttons inside an `AlertDialog` while leaving Cancel immediately clickable. */
function isConfirmControl(target: EventTarget | null, container: HTMLElement | null): boolean {
  if (!(target instanceof Element)) return false;
  const button = target.closest('button');
  if (button === null) return false;
  if (container !== null && !container.contains(button)) return false;
  const variant = button.getAttribute('data-variant');
  if (variant !== null) {
    if (CONFIRM_VARIANTS.has(variant)) return true;
    if (SAFE_VARIANTS.has(variant)) return false;
  }
  if (button.getAttribute('type') === 'submit') return true;
  const footer = button.closest('[data-alert-dialog-footer]') ?? container;
  if (footer !== null) {
    const buttons = [...footer.querySelectorAll('button')];
    if (buttons.length >= 2 && buttons[buttons.length - 1] === button) return true;
  }
  return false;
}

export function AlertDialog(props: DialogProps): ReactElement | null {
  return <Dialog {...props} />;
}

/**
 * A destructive confirmation: `DialogContent` marks it guarded (§4.3) for its role, raw CSS is
 * suspended before its content enters the page (§4.6), and while a pack's raw CSS is in use its
 * confirming button arms late (`ARMED_CONFIRM_DELAY_MS`).
 */
export function AlertDialogContent(
  props: Omit<DialogContentProps, 'role' | 'showCloseButton'>,
): ReactElement | null {
  const rawCssReady = useSuspendRawCss(true);
  const rawCssActive = useRawCssActive();
  const { guard } = useArmedConfirm(rawCssReady && rawCssActive);

  if (!rawCssReady) {
    return null;
  }

  const blockIfUnarmed = (event: SyntheticEvent): void => {
    if (!rawCssActive) return;
    let allowed = false;
    guard((_ev: SyntheticEvent): void => {
      allowed = true;
    })(event);
    if (!allowed) {
      event.stopPropagation();
    }
  };

  const handleClickCapture = (event: MouseEvent<HTMLDivElement>): void => {
    if (isConfirmControl(event.target, event.currentTarget)) {
      blockIfUnarmed(event);
    }
  };

  const handleKeyDownCapture = (event: KeyboardEvent<HTMLDivElement>): void => {
    if (isConfirmControl(event.target, event.currentTarget)) {
      blockIfUnarmed(event);
    }
  };

  const handleSubmitCapture = (event: FormEvent<HTMLDivElement>): void => {
    blockIfUnarmed(event);
  };

  const { children, ...rest } = props;
  return (
    <DialogContent {...rest} role="alertdialog" showCloseButton={false}>
      <div
        className="contents"
        onClickCapture={handleClickCapture}
        onKeyDownCapture={handleKeyDownCapture}
        onSubmitCapture={handleSubmitCapture}
      >
        {children}
      </div>
    </DialogContent>
  );
}

export const AlertDialogHeader: (props: DialogSectionProps) => ReactElement =
  DialogHeader;
export const AlertDialogTitle: (props: DialogSectionProps) => ReactElement =
  DialogTitle;
export const AlertDialogDescription: (
  props: DialogSectionProps,
) => ReactElement = DialogDescription;

export function AlertDialogFooter(props: DialogSectionProps): ReactElement {
  return (
    <div
      data-alert-dialog-footer="true"
      className={cn(
        'flex items-center justify-end gap-2 border-t border-border px-5 py-3',
        props.className,
      )}
    >
      {props.children}
    </div>
  );
}
