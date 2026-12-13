import type { NodePlugin } from '@prometheon/contracts';
import { harnessNodePlugin } from './harnessNodePlugin';
import { inputNodePlugin } from './inputNodePlugin';
import { loopControllerNodePlugin } from './loopControllerNodePlugin';

export { NodeCardShell } from './NodeCardShell';
export type { NodeCardShellProps } from './NodeCardShell';

export { LoopPackageContainer } from './LoopPackageContainer';
export type { LoopPackageContainerProps } from './LoopPackageContainer';

export { inputNodePlugin } from './inputNodePlugin';
export { harnessNodePlugin } from './harnessNodePlugin';
export { loopControllerNodePlugin } from './loopControllerNodePlugin';

export {
  extractQuotaUiProps,
  formatBreakReason,
  formatDurationMs,
  getBreakReasonTone,
} from './telemetry';
export type { QuotaUiProps } from './telemetry';

export const STARTER_NODE_PLUGINS: readonly NodePlugin[] = [
  inputNodePlugin,
  harnessNodePlugin,
  loopControllerNodePlugin,
];
