import { useRef, useState } from 'react';
import type { ChangeEvent, Dispatch, ReactElement, SetStateAction } from 'react';
import type { AgentId } from '@prometheon/contracts';
import { Button, FieldErrorText, IdenticonAvatar } from '@prometheon/ui';
import {
  AGENT_ICON_COLORS,
  AGENT_ICON_GLYPHS,
  getAgentIconColorMeta,
} from '../agentHelpers';
import { joinClassNames } from '../classNames';
import type { AgentFormValues } from './shared';

export const MAX_AVATAR_UPLOAD_BYTES: number = 256 * 1024;
const ALLOWED_AVATAR_MIMES: ReadonlySet<string> = new Set([
  'image/png',
  'image/jpeg',
  'image/webp',
]);

export interface AvatarFieldProps {
  readonly agentId: AgentId | null;
  readonly agentName: string;
  readonly avatarFile: string | null;
  readonly avatarUrl: string | null;
  readonly iconGlyph: string;
  readonly iconColor: string;
  readonly submitting: boolean;
  readonly uploadingAvatar: boolean;
  readonly isPicturePickerOpen: boolean;
  readonly avatarError: string | undefined;
  readonly onUploadFile: (file: File) => void;
  readonly onRemoveAvatar: () => void;
  readonly setValues: Dispatch<SetStateAction<AgentFormValues>>;
  readonly setIsPicturePickerOpen: Dispatch<SetStateAction<boolean>>;
}

export function AvatarField(props: AvatarFieldProps): ReactElement {
  const {
    agentId,
    agentName,
    avatarFile,
    avatarUrl,
    iconGlyph,
    iconColor,
    submitting,
    uploadingAvatar,
    isPicturePickerOpen,
    avatarError,
    onUploadFile,
    onRemoveAvatar,
    setValues,
    setIsPicturePickerOpen,
  } = props;

  const fileInputRef = useRef<HTMLInputElement | null>(null);
  const [failedSrc, setFailedSrc] = useState<string | null>(null);
  const [clientError, setClientError] = useState<string | null>(null);

  const iconColorMeta = getAgentIconColorMeta(iconColor);
  const hasImage =
    avatarUrl !== null &&
    avatarFile !== null &&
    avatarFile.trim().length > 0 &&
    failedSrc !== avatarUrl;
  const canUpload = agentId !== null;
  const effectiveError = clientError ?? avatarError;

  function handleFileChange(event: ChangeEvent<HTMLInputElement>): void {
    const file = event.currentTarget.files?.[0];
    event.currentTarget.value = '';
    if (file === undefined) {
      return;
    }
    if (file.type.length > 0 && !ALLOWED_AVATAR_MIMES.has(file.type)) {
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
    <div className="flex shrink-0 flex-col items-center gap-2">
      {hasImage ? (
        <img
          src={avatarUrl}
          alt={agentName || 'Agent picture'}
          data-testid="agent-identity-icon-preview"
          onError={(): void => {
            setFailedSrc(avatarUrl);
          }}
          className="h-14 w-14 rounded-lg object-cover select-none"
        />
      ) : iconGlyph.trim().length > 0 ? (
        <div
          data-testid="agent-identity-icon-preview"
          className={joinClassNames(
            'flex h-14 w-14 items-center justify-center rounded-lg font-mono text-xl font-semibold select-none',
            iconColorMeta.boxClassName,
          )}
        >
          <span>{iconGlyph}</span>
        </div>
      ) : (
        <IdenticonAvatar
          seed={agentId ?? (agentName || 'agent')}
          name={agentName || 'Agent'}
          size={56}
          testId="agent-identity-icon-preview"
        />
      )}

      <input
        ref={fileInputRef}
        type="file"
        accept="image/png,image/jpeg,image/webp"
        data-testid="agent-avatar-file-input"
        disabled={submitting || uploadingAvatar || !canUpload}
        onChange={handleFileChange}
        className="sr-only"
      />

      <div className="flex flex-wrap items-center justify-center gap-1">
        {canUpload ? (
          <Button
            type="button"
            variant="ghost"
            size="sm"
            disabled={submitting || uploadingAvatar}
            testId="agent-avatar-change-btn"
            onClick={(): void => {
              fileInputRef.current?.click();
            }}
          >
            {uploadingAvatar ? 'Uploading...' : 'Change'}
          </Button>
        ) : null}

        {canUpload && avatarFile !== null && avatarFile.trim().length > 0 ? (
          <Button
            type="button"
            variant="ghost"
            size="sm"
            disabled={submitting || uploadingAvatar}
            testId="agent-avatar-remove-btn"
            onClick={(): void => {
              setClientError(null);
              onRemoveAvatar();
            }}
          >
            Remove
          </Button>
        ) : null}

        <Button
          type="button"
          variant="ghost"
          size="sm"
          disabled={submitting}
          testId="agent-choose-picture-btn"
          onClick={(): void => {
            setIsPicturePickerOpen((prev) => !prev);
          }}
        >
          Icon
        </Button>
      </div>

      <FieldErrorText id="agent-avatar-error" message={effectiveError} />

      {isPicturePickerOpen ? (
        <div
          data-testid="agent-picture-picker"
          className="w-52 space-y-2.5 rounded-lg border border-border bg-popover p-3 text-popover-foreground shadow-pop"
        >
          <div className="flex items-center justify-between">
            <span className="text-xs font-medium text-popover-foreground">
              Icon
            </span>
            <button
              type="button"
              data-testid="agent-picture-picker-close"
              onClick={(): void => {
                setIsPicturePickerOpen(false);
              }}
              className="text-xs text-muted-foreground transition-colors hover:text-foreground"
            >
              Close
            </button>
          </div>
          <div>
            <p className="mb-1.5 text-[11px] text-muted-foreground">Glyph</p>
            <div className="grid grid-cols-4 gap-1">
              {AGENT_ICON_GLYPHS.map((glyph) => (
                <button
                  key={glyph}
                  type="button"
                  data-testid={`agent-glyph-${glyph}`}
                  onClick={(): void => {
                    setValues((prev) => ({ ...prev, iconGlyph: glyph }));
                  }}
                  className={joinClassNames(
                    'flex h-8 cursor-pointer items-center justify-center rounded-md font-mono text-xs transition-colors',
                    iconGlyph === glyph
                      ? 'bg-primary/14 text-primary'
                      : 'bg-secondary text-muted-foreground hover:bg-accent hover:text-foreground',
                  )}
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
                  key={color.id}
                  type="button"
                  aria-label={`Icon color ${color.label}`}
                  data-testid={`agent-icon-color-${color.id}`}
                  onClick={(): void => {
                    setValues((prev) => ({ ...prev, iconColor: color.id }));
                  }}
                  className={joinClassNames(
                    'h-5 w-5 cursor-pointer rounded-full transition-[transform,opacity]',
                    color.swatchClassName,
                    iconColor === color.id
                      ? 'scale-110 ring-2 ring-ring/60 ring-offset-2 ring-offset-popover'
                      : 'opacity-75 hover:opacity-100',
                  )}
                />
              ))}
            </div>
          </div>
        </div>
      ) : null}
    </div>
  );
}
