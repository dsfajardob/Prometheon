import { create } from 'zustand';
import type { StoreApi, UseBoundStore } from 'zustand';

/**
 * Which step the pointer (or keyboard focus) is on in the Step DAG timeline.
 * Kept out of the flow store so pointing at a step only re-renders the one canvas
 * frame that lights up, never the whole graph.
 */
export interface StepHoverStoreState {
  readonly hoveredStepId: string | null;
  readonly setHoveredStepId: (stepId: string | null) => void;
}

export const useStepHoverStore: UseBoundStore<StoreApi<StepHoverStoreState>> =
  create<StepHoverStoreState>((set) => ({
    hoveredStepId: null,
    setHoveredStepId: (stepId: string | null): void => {
      set((prev) =>
        prev.hoveredStepId === stepId ? prev : { hoveredStepId: stepId },
      );
    },
  }));
