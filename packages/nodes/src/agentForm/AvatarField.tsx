import { useRef, useState } from 'react';
import type { ChangeEvent, ReactElement } from 'react';
import type { AgentId } from '@prometheon/contracts';
import { Button, FieldErrorText, IdenticonAvatar } from '@prometheon/ui';
import { getAgentIconColorMeta } from '../agentHelpers';
import { joinClassNames } from '../classNames';

export const MAX_AVATAR_UPLOAD_BYTES: number = 256 * 1024;
const ALLOWED_MIMES: ReadonlySet<string> = new Set(['image/png', 'image/jpeg', 'image/webp']);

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
}

export function AvatarField(props: AvatarFieldProps): ReactElement {
  const {
    agentId, agentName, avatarFile, avatarUrl, iconGlyph, iconColor,
    submitting, uploadingAvatar, avatarError, onUploadFile, onRemoveAvatar,
  } = props;
  const fileInputRef = useRef<HTMLInputElement | null>(null);
  const [failedSrc, setFailedSrc] = useState<string | null>(null);
  const [clientError, setClientError] = useState<string | null>(null);

  const iconColorMeta = getAgentIconColorMeta(iconColor);
  const hasFile = avatarFile !== null && avatarFile.trim().length > 0;
  const hasImage = avatarUrl !== null && hasFile && failedSrc !== avatarUrl;
  const canUpload = agentId !== null;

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
    <>
      {hasImage ? (
        <img
          src={avatarUrl}
          alt={agentName || 'Agent picture'}
          data-testid="agent-identity-icon-preview"
          onError={(): void => { setFailedSrc(avatarUrl); }}
          className="h-14 w-14 rounded-lg object-cover select-none"
        />
      ) : iconGlyph.trim().length > 0 ? (
        <div
          data-testid="agent-identity-icon-preview"
          className={joinClassNames('flex h-14 w-14 items-center justify-center rounded-lg font-mono text-xl font-semibold select-none', iconColorMeta.boxClassName)}
        >
          <span>{iconGlyph}</span>
        </div>
      ) : (
        <IdenticonAvatar seed={agentId ?? (agentName || 'agent')} name={agentName || 'Agent'} size={56} testId="agent-identity-icon-preview" />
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
      {canUpload ? (
        <div className="flex items-center gap-1">
          <Button type="button" variant="ghost" size="sm" disabled={submitting || uploadingAvatar} testId="agent-avatar-change-btn" onClick={(): void => { fileInputRef.current?.click(); }}>
            {uploadingAvatar ? 'Uploading...' : 'Change'}
          </Button>
          {hasFile ? (
            <Button type="button" variant="ghost" size="sm" disabled={submitting || uploadingAvatar} testId="agent-avatar-remove-btn" onClick={(): void => { setClientError(null); onRemoveAvatar(); }}>
              Remove
            </Button>
          ) : null}
        </div>
      ) : null}
      <FieldErrorText id="agent-avatar-error" message={clientError ?? avatarError} />
    </>
  );
}
