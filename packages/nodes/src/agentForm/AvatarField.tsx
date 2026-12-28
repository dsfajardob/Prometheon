import { useEffect, useRef, useState } from 'react';
import type { ChangeEvent, ReactElement } from 'react';
import type { AgentId } from '@prometheon/contracts';
import { FieldErrorText, IdenticonAvatar, Popover, PopoverContent, PopoverTrigger, part, useI18n } from '@prometheon/ui';
import { AGENT_ICON_COLORS, AGENT_ICON_GLYPHS, getAgentIconColorMeta } from '../agentHelpers';
import { joinClassNames } from '../classNames';

export const MAX_AVATAR_UPLOAD_BYTES: number = 256 * 1024;
const ALLOWED_MIMES: ReadonlySet<string> = new Set(['image/png', 'image/jpeg', 'image/webp']);
const MENU_ITEM =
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
  const { t } = useI18n();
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
    const onKeyDown = (e: KeyboardEvent): void => { if (e.key === 'Escape') closedByEscapeRef.current = true; };
    window.addEventListener('keydown', onKeyDown, true);
    return (): void => { window.removeEventListener('keydown', onKeyDown, true); };
  }, [open]);

  useEffect((): void => {
    if (open) {
      popoverBodyRef.current?.querySelector<HTMLElement>(panel === 'icon' ? '[data-testid="agent-picture-back-btn"]' : 'button:not(:disabled)')?.focus();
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
    if (file.type.length > 0 && !ALLOWED_MIMES.has(file.type)) { setClientError(t('agentDialogs.avatar.badType')); return; }
    if (file.size > MAX_AVATAR_UPLOAD_BYTES) { setClientError(t('agentDialogs.avatar.tooBig')); return; }
    setClientError(null);
    setFailedSrc(null);
    onUploadFile(file);
  }

  return (
    <div ref={wrapperRef} className="flex flex-col items-start gap-1.5">
      <Popover open={open} onOpenChange={handleOpenChange}>
        <PopoverTrigger variant="ghost" ariaLabel={t('agentDialogs.avatar.label')} testId="agent-picture-trigger" className="h-14 w-14 cursor-pointer overflow-hidden rounded-lg p-0 hover:bg-transparent focus-visible:ring-2 focus-visible:ring-ring/45">
          {hasImage ? (
            <img src={avatarUrl} alt={agentName || t('agentDialogs.avatar.alt')} data-testid="agent-identity-icon-preview" onError={(): void => { setFailedSrc(avatarUrl); }} className="h-14 w-14 rounded-lg object-cover select-none" />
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
                  {...part('menu-item', { tone: 'neutral', state: { disabled: submitting || uploadingAvatar || !canUpload } })}
                  type="button" data-testid="agent-avatar-upload-btn" disabled={submitting || uploadingAvatar || !canUpload}
                  title={!canUpload ? t('agentDialogs.avatar.saveFirst') : undefined}
                  onClick={(): void => { handleOpenChange(false); fileInputRef.current?.click(); }}
                  className={MENU_ITEM}
                >
                  {t(uploadingAvatar ? 'agentDialogs.avatar.uploading' : 'agentDialogs.avatar.upload')}
                </button>
                <button {...part('menu-item', { tone: 'neutral', state: { disabled: submitting } })} type="button" data-testid="agent-avatar-icon-color-btn" disabled={submitting} onClick={(): void => { setPanel('icon'); }} className={MENU_ITEM}>{t('agentDialogs.avatar.iconColour')}</button>
                {hasFile && canUpload ? (
                  <button
                    {...part('menu-item', { tone: 'danger', state: { disabled: submitting || uploadingAvatar } })}
                    type="button" data-testid="agent-avatar-remove-btn" disabled={submitting || uploadingAvatar}
                    onClick={(): void => { setClientError(null); handleOpenChange(false); onRemoveAvatar(); }}
                    className="flex w-full cursor-pointer items-center rounded-sm px-2 py-1.5 text-left text-xs text-destructive transition-colors hover:bg-destructive/12 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/40 disabled:cursor-not-allowed disabled:opacity-45"
                  >
                    {t('agentDialogs.avatar.remove')}
                  </button>
                ) : null}
              </div>
            ) : (
              <div className="space-y-2.5 p-1.5">
                <div className="flex items-center justify-between gap-2">
                  <button {...part('button', { variant: 'ghost', size: 'xs' })} type="button" data-testid="agent-picture-back-btn" onClick={(): void => { setPanel('menu'); }} className="cursor-pointer rounded-sm text-xs text-muted-foreground transition-colors hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/40">{t('agentDialogs.avatar.back')}</button>
                  <span className="text-xs font-medium text-popover-foreground">{t('agentDialogs.avatar.iconColour')}</span>
                </div>
                <div>
                  <p className="mb-1.5 text-2xs text-muted-foreground">{t('agentDialogs.avatar.glyph')}</p>
                  <div className="grid grid-cols-4 gap-1">
                    {AGENT_ICON_GLYPHS.map((glyph) => (
                      <button
                        {...part('chip', { tone: iconGlyph === glyph ? 'accent' : 'neutral', state: { selected: iconGlyph === glyph } })}
                        key={glyph} type="button" data-testid={`agent-glyph-${glyph}`} onClick={(): void => { onChangeIconGlyph(glyph); }}
                        className={joinClassNames('flex h-8 cursor-pointer items-center justify-center rounded-md font-mono text-xs transition-colors', iconGlyph === glyph ? 'bg-primary/14 text-primary' : 'bg-secondary text-muted-foreground hover:bg-accent hover:text-foreground')}
                      >{glyph}</button>
                    ))}
                  </div>
                </div>
                <div>
                  <p className="mb-1.5 text-2xs text-muted-foreground">{t('agentDialogs.avatar.accent')}</p>
                  <div className="flex flex-wrap gap-1.5">
                    {AGENT_ICON_COLORS.map((color) => (
                      <button
                        {...part('chip', { tone: 'neutral', state: { selected: iconColor === color.id } })}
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
      <input {...part('field', { size: 'sm', state: { disabled: submitting || uploadingAvatar || !canUpload } })} ref={fileInputRef} type="file" accept="image/png,image/jpeg,image/webp" data-testid="agent-avatar-file-input" disabled={submitting || uploadingAvatar || !canUpload} onChange={handleFileChange} className="sr-only" />
      <FieldErrorText id="agent-avatar-error" message={clientError ?? avatarError} className="max-w-44" />
    </div>
  );
}
