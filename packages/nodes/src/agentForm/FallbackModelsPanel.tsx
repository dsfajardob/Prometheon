import type { Dispatch, ReactElement, SetStateAction } from 'react';
import type { HarnessModelDef } from '@prometheon/contracts';
import { Button } from '@prometheon/ui';
import { Plus, X } from 'lucide-react';
import type { AgentFormValues } from './shared';

export interface FallbackModelsPanelProps {
  readonly values: AgentFormValues;
  readonly submitting: boolean;
  readonly catalogModels: readonly HarnessModelDef[];
  readonly availableFallbackModels?: readonly string[] | undefined;
  readonly isAddingFallback: boolean;
  readonly customFallbackInput: string;
  readonly setValues: Dispatch<SetStateAction<AgentFormValues>>;
  readonly setIsAddingFallback: Dispatch<SetStateAction<boolean>>;
  readonly setCustomFallbackInput: Dispatch<SetStateAction<string>>;
}

export function FallbackModelsPanel(
  props: FallbackModelsPanelProps,
): ReactElement {
  const {
    values,
    submitting,
    catalogModels,
    availableFallbackModels,
    isAddingFallback,
    customFallbackInput,
    setValues,
    setIsAddingFallback,
    setCustomFallbackInput,
  } = props;

  function handleAddFallbackModel(modelLabel: string): void {
    const trimmed = modelLabel.trim();
    if (trimmed.length === 0) {
      return;
    }
    setValues((prev) => {
      if (prev.fallbackModels.includes(trimmed)) {
        return prev;
      }
      return {
        ...prev,
        fallbackModels: [...prev.fallbackModels, trimmed],
      };
    });
  }

  function handleRemoveFallbackModel(modelLabel: string): void {
    setValues((prev) => ({
      ...prev,
      fallbackModels: prev.fallbackModels.filter((item) => item !== modelLabel),
    }));
  }

  const fallbackSuggestions: readonly {
    readonly id: string;
    readonly label: string;
  }[] = (
    availableFallbackModels !== undefined
      ? Array.from(new Set(availableFallbackModels)).map((id) => ({
          id,
          label: id,
        }))
      : catalogModels.map((model) => ({
          id: model.id,
          label: model.label,
        }))
  ).filter((candidate) => !values.fallbackModels.includes(candidate.id));

  return (
    <div data-testid="agent-fallback-section" className="space-y-2.5">
      <p className="text-xs font-medium text-foreground">If it runs out</p>

      {values.fallbackModels.length === 0 ? (
        <p className="text-xs text-muted-foreground">
          Nothing is chosen. When its model cannot be used, the agent stops
          and goes on when it is back.
        </p>
      ) : (
        <div className="flex flex-wrap gap-1.5">
          {values.fallbackModels.map((fallbackModel, idx) => (
            <span
              key={fallbackModel}
              data-testid={`agent-fallback-selected-${String(idx)}`}
              className="inline-flex items-center gap-1.5 rounded-sm bg-secondary px-2 py-1 text-xs text-secondary-foreground"
            >
              <span>{fallbackModel}</span>
              <button
                type="button"
                aria-label={`Remove fallback ${fallbackModel}`}
                onClick={(): void => {
                  handleRemoveFallbackModel(fallbackModel);
                }}
                className="rounded-full text-muted-foreground transition-colors hover:text-foreground"
              >
                <X className="h-3 w-3" aria-hidden="true" />
              </button>
            </span>
          ))}
        </div>
      )}

      <div className="flex flex-wrap items-center gap-1.5">
        {fallbackSuggestions.map((candidate) => (
          <button
            key={candidate.id}
            type="button"
            disabled={submitting}
            onClick={(): void => {
              handleAddFallbackModel(candidate.id);
            }}
            className="inline-flex cursor-pointer items-center gap-1 rounded-sm px-2 py-1 text-xs text-muted-foreground transition-colors hover:bg-accent hover:text-accent-foreground"
          >
            <Plus className="h-3 w-3 shrink-0" aria-hidden="true" />
            <span>{candidate.label}</span>
          </button>
        ))}

        <button
          type="button"
          disabled={submitting}
          data-testid="agent-fallback-add-btn"
          onClick={(): void => {
            setIsAddingFallback((prev) => !prev);
          }}
          className="inline-flex cursor-pointer items-center gap-1 rounded-sm px-2 py-1 text-xs font-medium text-primary transition-colors hover:bg-primary/10"
        >
          <Plus className="h-3 w-3 shrink-0" aria-hidden="true" />
          <span>Add a model</span>
        </button>
      </div>

      {isAddingFallback ? (
        <div className="flex items-center gap-2">
          <input
            type="text"
            data-testid="agent-fallback-custom-input"
            aria-label="Custom fallback model"
            value={customFallbackInput}
            onChange={(event): void => {
              setCustomFallbackInput(event.currentTarget.value);
            }}
            placeholder="Enter fallback model id"
            className="h-8 min-w-0 flex-1 rounded-md border border-input bg-field px-2.5 font-mono text-xs text-foreground placeholder:text-muted-foreground transition-colors hover:border-border-strong focus:border-ring focus:outline-none focus:ring-2 focus:ring-ring/25"
          />
          <Button
            type="button"
            variant="secondary"
            size="sm"
            testId="agent-fallback-custom-submit"
            disabled={customFallbackInput.trim().length === 0}
            onClick={(): void => {
              handleAddFallbackModel(customFallbackInput);
              setCustomFallbackInput('');
              setIsAddingFallback(false);
            }}
          >
            Add
          </Button>
        </div>
      ) : null}

      <label
        htmlFor="agent-fallback-when-judging"
        className="flex cursor-pointer items-center gap-2 pt-1 text-xs text-foreground"
      >
        <input
          id="agent-fallback-when-judging"
          type="checkbox"
          disabled={submitting}
          checked={values.fallbackWhenJudging}
          onChange={(event): void => {
            const checked = event.currentTarget.checked;
            setValues((prev) => ({
              ...prev,
              fallbackWhenJudging: checked,
            }));
          }}
          className="h-3.5 w-3.5 accent-primary"
        />
        <span className="underline decoration-dotted underline-offset-4">
          Also when it judges
        </span>
        <span className="text-muted-foreground">
          Otherwise it waits for its own model whenever it gives a verdict
        </span>
      </label>
    </div>
  );
}
