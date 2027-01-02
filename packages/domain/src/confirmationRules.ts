import type { AppSettings, ConfirmableAction } from '@prometheon/contracts';

/** The actions whose confirmation the user may turn off: each one can be undone (D-069). */
export const CONFIRMABLE_ACTIONS: readonly ConfirmableAction[] = ['duplicate_flow', 'delete_flow', 'delete_nodes'];

function isConfirmableAction(action: string): action is ConfirmableAction {
  return CONFIRMABLE_ACTIONS.some((a) => a === action);
}

/** True unless the user turned this action's confirmation off; an action that cannot be undone always asks. */
export function shouldConfirm(action: string, preferences: Pick<AppSettings, 'confirmations'>): boolean {
  if (!isConfirmableAction(action)) return true;
  return !(preferences.confirmations?.skip ?? []).includes(action);
}

/** The skip list after the user turns one confirmation on or off, in a fixed order. */
export function withConfirmation(preferences: Pick<AppSettings, 'confirmations'>, action: ConfirmableAction, ask: boolean): ConfirmableAction[] {
  const skip = preferences.confirmations?.skip ?? [];
  return CONFIRMABLE_ACTIONS.filter((a) => (a === action ? !ask : skip.includes(a)));
}
