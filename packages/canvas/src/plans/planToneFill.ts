import type { MeterTone } from '@prometheon/contracts';

export const TONE_FILL: Readonly<Record<MeterTone, string>> = {
  calm: 'bg-status-success',
  amber: 'bg-status-warning',
  red: 'bg-status-error',
  none: 'bg-muted-foreground/30',
};
