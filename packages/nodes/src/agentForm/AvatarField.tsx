import { useEffect, useRef, useState } from 'react';
import type { ChangeEvent, ReactElement } from 'react';
import type { AgentId } from '@prometheon/contracts';
import { FieldErrorText, IdenticonAvatar, Popover, PopoverContent, PopoverTrigger } from '@prometheon/ui';
import { AGENT_ICON_COLORS, AGENT_ICON_GLYPHS, getAgentIconColorMeta } from '../agentHelpers';
import { joinClassNames } from '../classNames';

export const MAX_AVATAR_UPLOAD_BYTES: number = 256 * 1024;
const ALLOWED_MIMES: ReadonlySet<string> = new Set(['image/png', 'image/jpeg', 'image/webp']);
const MENU_ITEM_CLASS =
  'flex w-full cursor-pointer items-center rounded-sm px-2 py-1.5 text-left text-xs text-popover-foreground transition-colors hover:bg-accent hover:text-accent-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/40 disabled:cursor-not-allowed disabled:opacity-45';

export interface AvatarFieldProps {
  readonly agentId: AgentId | null;
  readonly agentName: string;
  readonly avatarFile: string | null;
  readonly avatarUrl: string | null;
  readonly iconGlyph: string;
  readonly iconColor: string;
  readonly submitting: boolean;
  readonly uploadingAvatar: boolean;
  readonly avatarError: string | undefined;
  readonly onUploadFile: (file: File) => void;
  readonly onRemoveAvatar: () => void;
  readonly onChangeIconGlyph: (glyph: string) => void;
  readonly onChangeIconColor: (colorId: string) => void;
}

export function AvatarField(props: AvatarFieldProps): ReactElement {
  const {
    agentId, agentName, avatarFile, avatarUrl, iconGlyph, iconColor,
    submitting, uploadingAvatar, avatarError, onUploadFile, onRemoveAvatar,
    onChangeIconGlyph, onChangeIconColor,
  } = props;
  const fileInputRef = useRef<HTMLInputElement | null>(null);
  const wrapperRef = useRef<HTMLDivElement | null>(null);
  const popoverBodyRef = useRef<HTMLDivElement | null>(null);
  const closedByEscapeRef = useRef<boolean>(false);
  const [open, setOpen] = useState<boolean>(false);
  const [panel, setPanel] = useState<'menu' | 'icon'>('menu');
  const [failedSrc, setFailedSrc] = useState<string | null>(null);
  const [clientError, setClientError] = useState<string | null>(null);

  const iconColorMeta = getAgentIconColorMeta(iconColor);
  const hasFile = avatarFile !== null && avatarFile.trim().length > 0;
  const hasImage = avatarUrl !== null && hasFile && failedSrc !== avatarUrl;
  const canUpload = agentId !== null;

  useEffect((): (() => void) | undefined => {
    if (!open) return undefined;
    function onKeyDown(event: KeyboardEvent): void {
      if (event.key === 'Escape') closedByEscapeRef.current = true;
    }
    window.addEventListener('keydown', onKeyDown, true);
    return (): void => { window.removeEventListener('keydown', onKeyDown, true); };
  }, [open]);

  useEffect((): void => {
    if (open) {
      const selector = panel === 'icon' ? '[data-testid="agent-picture-back-btn"]' : 'button:not(:disabled)';
      popoverBodyRef.current?.querySelector<HTMLElement>(selector)?.focus();
    } else if (closedByEscapeRef.current) {
      closedByEscapeRef.current = false;
      wrapperRef.current?.querySelector<HTMLElement>('[data-testid="agent-picture-trigger"]')?.focus();
    }
  }, [open, panel]);

  function handleOpenChange(nextOpen: boolean): void {
    setOpen(nextOpen);
    if (!nextOpen) setPanel('menu');
  }

  function handleFileChange(event: ChangeEvent<HTMLInputElement>): void {
    const file = event.currentTarget.files?.[0];
    event.currentTarget.value = '';
    if (file === undefined) return;
    if (file.type.length > 0 && !ALLOWED_MIMES.has(file.type)) {
      setClientError('Choose a PNG, JPEG, or WebP image.');
      return;
    }
    if (file.size > MAX_AVATAR_UPLOAD_BYTES) {
      setClientError('Picture must be 256 KiB or smaller.');
      return;
    }
    setClientError(null);
    setFailedSrc(null);
    onUploadFile(file);
  }

  return (
    <div ref={wrapperRef} className="flex flex-col items-start gap-1.5">
      <Popover open={open} onOpenChange={handleOpenChange}>
        <PopoverTrigger
          variant="ghost" ariaLabel="Picture" testId="agent-picture-trigger"
          className="h-14 w-14 cursor-pointer overflow-hidden rounded-lg p-0 hover:bg-transparent focus-visible:ring-2 focus-visible:ring-ring/45"
        >
          {hasImage ? (
            <img
              src={avatarUrl} alt={agentName || 'Agent picture'} data-testid="agent-identity-icon-preview"
              onError={(): void => { setFailedSrc(avatarUrl); }}
              className="h-14 w-14 rounded-lg object-cover select-none"
            />
          ) : iconGlyph.trim().length > 0 ? (
            <div data-testid="agent-identity-icon-preview" className={joinClassNames('flex h-14 w-14 items-center justify-center rounded-lg font-mono text-xl font-semibold select-none', iconColorMeta.boxClassName)}>
              <span>{iconGlyph}</span>
            </div>
          ) : (
            <IdenticonAvatar seed={agentId ?? (agentName || 'agent')} name={agentName || 'Agent'} size={56} testId="agent-identity-icon-preview" />
          )}
        </PopoverTrigger>

        <PopoverContent align="start" testId="agent-picture-picker" className="w-56 p-1.5">
          <div ref={popoverBodyRef}>
            {panel === 'menu' ? (
              <div className="flex flex-col gap-0.5">
                <button
                  type="button" data-testid="agent-avatar-upload-btn"
                  disabled={submitting || uploadingAvatar || !canUpload}
                  title={!canUpload ? 'Save the agent first to upload an image.' : undefined}
                  onClick={(): void => { handleOpenChange(false); fileInputRef.current?.click(); }}
                  className={MENU_ITEM_CLASS}
                >
                  {uploadingAvatar ? 'Uploading…' : 'Upload image…'}
                </button>
                <button type="button" data-testid="agent-avatar-icon-color-btn" disabled={submitting} onClick={(): void => { setPanel('icon'); }} className={MENU_ITEM_CLASS}>
                  Icon and colour
                </button>
                {hasFile && canUpload ? (
                  <button
                    type="button" data-testid="agent-avatar-remove-btn" disabled={submitting || uploadingAvatar}
                    onClick={(): void => { setClientError(null); handleOpenChange(false); onRemoveAvatar(); }}
                    className="flex w-full cursor-pointer items-center rounded-sm px-2 py-1.5 text-left text-xs text-destructive transition-colors hover:bg-destructive/12 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/40 disabled:cursor-not-allowed disabled:opacity-45"
                  >
                    Remove picture
                  </button>
                ) : null}
              </div>
            ) : (
              <div className="space-y-2.5 p-1.5">
                <div className="flex items-center justify-between gap-2">
                  <button type="button" data-testid="agent-picture-back-btn" onClick={(): void => { setPanel('menu'); }} className="cursor-pointer rounded-sm text-xs text-muted-foreground transition-colors hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/40">
                    Back
                  </button>
                  <span className="text-xs font-medium text-popover-foreground">Icon and colour</span>
                </div>
                <div>
                  <p className="mb-1.5 text-[11px] text-muted-foreground">Glyph</p>
                  <div className="grid grid-cols-4 gap-1">
                    {AGENT_ICON_GLYPHS.map((glyph) => (
                      <button
                        key={glyph} type="button" data-testid={`agent-glyph-${glyph}`}
                        onClick={(): void => { onChangeIconGlyph(glyph); }}
                        className={joinClassNames('flex h-8 cursor-pointer items-center justify-center rounded-md font-mono text-xs transition-colors', iconGlyph === glyph ? 'bg-primary/14 text-primary' : 'bg-secondary text-muted-foreground hover:bg-accent hover:text-foreground')}
                      >
                        {glyph}
                      </button>
                    ))}
                  </div>
                </div>
                <div>
                  <p className="mb-1.5 text-[11px] text-muted-foreground">Accent</p>
                  <div className="flex flex-wrap gap-1.5">
                    {AGENT_ICON_COLORS.map((color) => (
                      <button
                        key={color.id} type="button" aria-label={`Icon color ${color.label}`} data-testid={`agent-icon-color-${color.id}`}
                        onClick={(): void => { onChangeIconColor(color.id); }}
                        className={joinClassNames('h-5 w-5 cursor-pointer rounded-full transition-[transform,opacity]', color.swatchClassName, iconColor === color.id ? 'scale-110 ring-2 ring-ring/60 ring-offset-2 ring-offset-popover' : 'opacity-75 hover:opacity-100')}
                      />
                    ))}
                  </div>
                </div>
              </div>
            )}
          </div>
        </PopoverContent>
      </Popover>

      <input
        ref={fileInputRef} type="file" accept="image/png,image/jpeg,image/webp"
        data-testid="agent-avatar-file-input" disabled={submitting || uploadingAvatar || !canUpload}
        onChange={handleFileChange} className="sr-only"
      />
      <FieldErrorText id="agent-avatar-error" message={clientError ?? avatarError} className="max-w-44" />
    </div>
  );
}
