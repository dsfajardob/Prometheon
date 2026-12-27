# Review: LANGUAGE (Spanish UI), `feature/EPC-016-LANGUAGE` at c0deddad

Diff against the merge base with `dev`, 868629af: 390 files, +22.6k/-8.0k. VALID1 is not in it and was not reviewed.

## Verdict: PASS

Nothing blocks. Five small items should go in with the fix round; the rest is for Line C.

The sweep changed no behaviour that I could find, apart from item 1 below. No translated string is used as a key, an id, a comparison value or a form value, and no flow file, card or session record receives Spanish text.

## What was run

- **Tests:** the whole vitest suite in a detached worktree at c0deddad: 287 files, 2,728 tests, all pass at 1440x900 (`scripts/vitest.setup.ts` is unchanged). `tsc --build` exits 0.
- **Catalog script** over `en.ts` and `es.ts`:
  - 5,819 keys each, the same set, no duplicate key in either file;
  - no empty value;
  - placeholder names and counts match for every key.
- **Call-site script:** 5,270 literal `t('key', {...})` calls checked against the catalog's placeholders. None leaves a placeholder unfilled.
- **Rendered-screen scan** (a throwaway test, deleted): 14 top-level pages and the 9 session views in English and in Spanish. No raw key, no unfilled `{name}`, no `undefined` or `NaN` on screen.
- The worktree is removed and the main checkout is untouched.

## Line B's design, checked

1. **Codes next to the English sentences: holds.** `breakRuleProblems`, `validateSubflowTree`, `subflowNodeProblems`, `validateFlowInterface` and `describeSessionStand` still return the same English text, now built from the findings. A few domain helpers were replaced instead of kept (`describeDeliverResponse` → `deliverNotice`, `moneyShown` → `moneyShownParts`, the `SUB_RUN_*_WORDS` tables); their tests moved with them.
2. **Saved values stay English: holds, with one exception** (item 1). Node default labels in every `createDefaultNode` (`Agent`, `Loop`, `Input`, `Flow`…), `DEFAULT_CORE_INSTRUCTION`, the default turn text and the builder chat title are still English literals.
3. **Glossary: holds.** By script: harness 26 of 26 keys, Backlog 20 of 20, Worktree 10 of 10, YOLO 20 of 20, Brief in all 20 keys that use the noun, gate as "Punto de control" 16 of 16.
4. **"One English UI change": not exact.** At least five more English texts changed, all harmless:
   - "Game studio, Jam studio." is now "Game studio and Jam studio.";
   - "12000" is now "12,000";
   - "1 runs" is now "1 run";
   - "held (quota)" is now "held (out of quota)";
   - the New Session defaults show "Squash under my name" where they showed `UseGitConfig`.
5. **Known leftovers: confirmed, and there are more** (item 4 and Line C).

## Blocking

None.

## Take with the fix

1. **Prompt Lab saves a Spanish default label into the experiment record.** `packages/canvas/src/plugins/prompt_lab/PromptLabPage.tsx:322` and `:359`.
   - Scenario: in Spanish, add a case or a variant and leave its label empty. The record is saved with `label: "Caso 3"` or `"Variante 2"`. At the base it was `Case 3` / `Variant 2`.
   - This is the one place that breaks design point 2.
   - Fix: write the English literal again (`` `Case ${String(exp.cases.length + 1)}` ``, `` `Variant ${String(exp.variants.length + 1)}` ``).

2. **The flow-step frame on the canvas keeps the old language after a switch.** `packages/nodes/src/SubFlowFrameNode.tsx:95`, `:187`, `:261`, `:277`.
   - The frame reads the language through a module-level `tr` and never subscribes; both views are wrapped in `memo`.
   - Verified with a throwaway test: a React Flow parent re-rendered in Spanish, and the frame's chevron still said "Open Build".
   - Scenario: a flow with a step that runs another flow is open, and the user switches language from the command palette. The frame's tooltips, "takes / returns" line and asset count stay in the old language until the node changes.
   - Fix: call `useI18n()` at the top of `SubFlowFrameNode` and `SubFlowInnerFlowNodeView`, as `AnswerGatePanel` does. These are the only memoized components without a subscription.

3. **The offline announcement for screen readers is hardcoded English.** `packages/canvas/src/FlowWorkbench.tsx:204`.
   - The visible strip is translated (`connection.offline`), the live-region text is not. It showed up in the Spanish scan.
   - Fix: pass `translate(locale, 'connection.offline')`.

4. **Two consent texts are still English and are not on the known-leftover list.**
   - `packages/canvas/src/session/launchFormHelpers.ts:113-160` (`formatLaunchSummary`), shown at `NewSessionModal.tsx:1235`. It tells the user what starting the session does, including "Goes on without waiting for your approvals."
   - `packages/canvas/src/settings/PluginTrustReview.tsx:11-43`. It lists what a plugin runs, reads and writes before the install.
   - Scenario: a Spanish user starts a YOLO session or installs a plugin and reads the one paragraph that matters in English.
   - Fix: about 35 strings, as codes and catalog keys. If this waits, add both files to the known-leftover list by decision.

5. **Spanish catalog corrections** (`packages/ui/src/i18n/es.ts`).
   - `:3560` `cardKind.integration` is "Integration"; it should be "Integración".
   - `:5379-5381` and `:5427` say "flows", "Flow", "flow"; everywhere else it is "flujo".
   - The same permanent delete reads differently on its two screens:
     - `:1633` "Eliminar para siempre" in the drawer (`versions/RecentlyDeletedDrawer.tsx`);
     - `:1841` "Eliminar del todo" in Settings (`settings/RecentlyDeletedPanel.tsx`).
   - "For good" is "del todo" in 10 keys and "para siempre" in 4. Pick one; "para siempre" is the clearer of the two for permanence.

## Line C

- **More English leftovers**, none listed as known:
  - `NewSessionModal.tsx:1827-1832` ("Plans: … % used", "not reported");
  - `SubFlowLaunchPreview.tsx:48`;
  - `SessionTreeBreadcrumb.tsx:105` (aria-label);
  - `flows/FlowGraphListView.tsx:665` (shows `lastConnectionError` raw, where `FlowWorkbench` uses the note);
  - `nodes/src/telemetry.ts:53-63` (loop break reasons on the loop card);
  - `nodes/src/BaseFlowSlotNode.tsx:166`;
  - `flows/useDefinitionUpdates.ts:109`;
  - `session/useLiveNestedPipeline.ts:211`, `:226`;
  - `workspace/BaseFlowCanvas.tsx:229`;
  - the fallback error sentences in `FlowWorkbench.tsx:442-1574`;
  - `flowInterface.takes` wraps an English `{why}` from `validateDataFields`;
  - `session.stand.status` shows the raw status enum.
- **About 20 counted strings have no singular form**, so a count of 1 reads "1 commits" or "1 items need you", in both languages: `shell.sidebar.needYou`, `yolo.commits`, `summary.branchLine`, `inspector.times`, `replay.outputs`, `flows.import.bundleDone`. English said the same before the sweep, so this is not a regression. Each needs a `.one` / `.other` pair.
- **`translate` has no runtime fallback** (`packages/ui/src/i18n/index.tsx:83-90`). The types guarantee every key, so a missing key cannot ship. A wire value outside its union (a newer daemon) gives `undefined`: blank text, or a throw when params are passed. Falling back to English and then to the key is two lines.
- **The language has no guard against a settings load already in flight** (`packages/canvas/src/settings/applySettings.ts:207`). The theme has one a few lines above. A pick made while a load is in flight can flip back and forth once. A new browser profile also paints in the browser's language until the saved one arrives; the theme behaves the same way.
- **Regional formats follow the language only.** `es` gives Spain's numbers ("1.234.567,5") to a Mexican browser, and `en` gives US dates and a 12-hour clock to a British one under the "system" style. Passing `navigator.language` when it starts with the chosen language would keep the region.
- **`useI18n().t` is a new function on every render**, so the two memos that list it recompute each time (`FlowCanvas.tsx:6399`, `flows/StepInspectorDrawer.tsx:626`). Use `locale` as the dependency.
- **Command palette keywords are English only** (`FlowWorkbench.tsx:1374-1384`: 'template', 'harness', 'glossary'), so "plantilla" finds nothing by keyword.
- **React Flow's own keyboard help** ("Press enter or space to select a node…") stays English; `ariaLabelConfig` can carry it.
- **`domain/nodeReplacement.ts:959`** puts the Loop plugin's `displayName`, now translated, into the English sentence it keeps. The codes carry the real message, so only the English fallback is mixed.

## Checked and fine

- **Locale mechanism:**
  - chosen from `localStorage['prometheon.locale.v1']`, else the browser (`es*` is Spanish, everything else English);
  - saved as `locale.language` in the app settings, where the file wins;
  - read at module load and in `index.html`, so the first paint is right once a choice is kept;
  - follows other tabs through the `storage` event.
- **Interpolation:** one pass, a function replacement, so a value cannot inject another placeholder. Everything renders as React text; there is no `dangerouslySetInnerHTML` in the packages, and the SVG card export escapes every value.
- **Plurals:** 305 `.one` / `.other` keys chosen by `n === 1`, which is right for Spanish, 0 included. The strings without a pair are under Line C.
- **HC6:**
  - no `package.json`, `tsconfig` or lockfile changed;
  - `ui`, `nodes` and `inspectors` do not import `@prometheon/domain`;
  - no i18n library: about 260 lines of its own over `Intl` (`index.tsx`, `formatters.ts`, `types.ts`).
- **Text comparisons that remain are against English wire text:** the Pi "Billing" fact, "Process cleanup:", "Brief from". The one comparison against a label (`getFolderLinkStatusMeta(folder).label === 'Non-Git'`) became a code (`folderLinkState`).
- **Tests:** the parity test asserts five lists (missing each way, empty each way, placeholders). The Spanish-screen test asserts the Spanish heading of 12 pages, that named English chrome is gone, Spanish dates and "1.234.567", and that titles, briefs and agent names stay as written. Only 93 test lines were removed in the whole sweep.

## Spanish quality

Keys were read across Home, Sessions, Board, Flows, Settings, Recently Deleted and the delete dialogs, well past the 80 asked for. A script also went over all 5,819 values for glossary terms and usted forms. The catalog has no Diagnostics screen of its own; the two keys that say it read "Diagnóstico".

- **Register:** natural, and "tú" throughout. A scan for usted forms found none: "Corrige los campos marcados abajo", "Detenla primero y luego bórrala".
- **Destructive wording is faithful.** Nothing understates a loss:
  - "Los commits y el trabajo sin confirmar de esta tarjeta se perderán para siempre."
  - "Este agente del proyecto se elimina del todo. No pasa a Eliminados recientemente y no se puede recuperar."
  - "Olvidar" keeps its meaning: "Prometheon olvida este proyecto. Sus sesiones y archivos se quedan en …/.prometheon y vuelven si añades la carpeta de nuevo."
  - Undo: "Para deshacerlo, pulsa Deshacer en el aviso o recupéralo desde Eliminados recientemente."
- **Inconsistent terms** beyond item 5:
  - of the 79 keys whose English says "delete", 66 say "Eliminar" and 10 say "Borrar"; the card ones are "Borrar" (`summary.delete`, `board.delete.cardAndWork`, `session.cardDelete.*`);
  - the restore button is "Restaurar" while the text around it says "recuperar" (`recentlyDeleted.restoreFailed`, `recentlyDeleted.purgeHint`);
  - "asset" is "recurso" in 42 keys and stays "asset" in 18 (`artDir.*`, `folders.*`, `assetCompare.*`).
- **Awkward:**
  - `session.deliveredByParent` "La entrega su paso padre" reads as a noun phrase at first; "Lo entrega su paso padre" is clearer.
  - `board.light.checked` "En revisión" for the automatic check sits next to "Revisión humana"; "En comprobación" keeps them apart.
  - "the Backlog" lost its article in places: "Devuelta a Backlog" (`board.move.returned`) beside "devuélvela al Backlog" (`refusal.card_running`).

## Orchestrator ruling (2026-12-27)
PASS. Line B takes Fix 1-5 before the final LANGUAGE gate:
- **Fix 1:** an empty Prompt Lab label saves English ("Case N" / "Variant N") into the record; only the display is translated.
- **Fix 2:** SubFlowFrameNode re-renders on a language switch. Add a test.
- **Fix 3:** the offline announcement is translated.
- **Fix 4:** the launch summary and the plugin trust review are translated. These are consent texts, so the Spanish must say exactly what the English says.
- **Fix 5:** "Integración", "flujo(s)", and one wording for the same permanent-delete action on both screens.
The review's Line C notes go to docs/plan/AUDIT-DECISIONS.md. The VALID1/VALID3/VALID4/DEV2 delta gets a short Fable check on the final tip.

## Delta check (93580a2b)

Only what changed since c0deddad: the fix round (0e019a9e), VALID1, VALID3 and VALID4 (beff474a, 79aeaea8, 681cc2da), DEV2 and DEV2b (c5f6e3b2, 9a7f72d5), the merge of dev (45633f70) and the two dropped tests (f82a46d3). Read from the commits, without a checkout. No test was run here; the full gate on the tip is the orchestrator's.

### Verdict: PASS

Nothing blocks. The five fixes are done as ruled, the merge kept dev's behaviour, and the catalogs are in step. Seven short takes follow, none of them for this merge.

### What was run

- **Catalog script** over `en.ts` and `es.ts` at the tip:
  - 6,015 keys each (196 new, none removed), the same set, no duplicate key, no empty value;
  - placeholder names match for every key;
  - no English value changed; 15 Spanish values changed, all of them Fix 5.
- **Call-site script:** 5,432 literal calls checked against the catalog's placeholders, and the 46 `say(...)` calls of `domain/src/validation.ts` against `validation.<key>`. None leaves a placeholder unfilled.
- **`git show --remerge-diff 45633f70`:** four files, the conflict regions only.
- **Tip against dev (6c81f43d):** every file that only dev owns is the same at the tip, apart from LANGUAGE's own `locale.language` contract.

### 1. The fix round (2c145546)

All five take-now items are fixed, and fixed correctly.

- **Fix 1:** `PromptLabPage.tsx:323` and `:360` save `Variant N` and `Case N` again. `labLabels.ts` translates only that default, at every place a label is shown: the matrix column and row, the variant select, the case list, the score table and the "now current" toast. The new test asserts the saved value.
- **Fix 2:** `useI18n()` is called in `SubFlowFrameNode` (`:189`) and `SubFlowInnerFlowNodeView` (`:282`). `LiveParts` and `FrameBox` are plain children, so they follow. The new test puts the frame under a memoized parent and switches the language.
- **Fix 3:** `FlowWorkbench.tsx:205` says `connection.offline`, the same sentence as before in English. A switch of language while offline does not announce it a second time.
- **Fix 4:** 51 keys. `formatLaunchSummary` takes the locale and its one caller passes it (`NewSessionModal.tsx:901`); `PluginTrustReview` and both callers of `incompatibleSentence` do the same. Read against the English line by line, the Spanish says the same in each: "Sigue adelante sin esperar tus aprobaciones.", "(solo los nombres, nunca sus valores)", "Inicia ejecuciones de CLI, que gastan la cuota de tu CLI."
- **Fix 5:** "Integración"; no "flow" or "flows" left as a word in a Spanish value; no "del todo" left. Every key whose English says "for good" says "para siempre", so both screens read "Eliminar para siempre".

### 2. VALID1, VALID3, VALID4, DEV2 and DEV2b

- **Validation (87 keys).** The domain keeps each English `message` and adds its words as data; the canvas says them.
  - The two places that pair a diagnostic with its finding by position are one to one and in the same order (`domain/src/validation.ts:692-703` against `contracts/src/mixedFlowRules.ts` and `subflowRules.ts:304-316`). No diagnostic gets another one's sentence.
  - A diagnostic with no local twin keeps its text as sent.
  - The English catalog values are the sentences the domain and the contracts still build, so the English panel reads as before.
- **Deleting a project's records (10 keys).** `RecentlyDeletedPanel.tsx` and `ProjectRecordsChoice.tsx` differ from dev's only by keys: the second confirmation, the Enter and double-click guards and the focus on Cancel are untouched. The Spanish is faithful: "¿Eliminar para siempre los registros de {name}?", "Esto no se puede deshacer."
- **Diagnostics, This computer, the Home notice, the About row and the sidebar entry (48 keys).** Every string of `DiagnosticsPage.tsx` and `PlatformServicesPanel.tsx` goes through a key. The sidebar label is a key rendered through `t` (`AppSidebar.tsx:258`, `:551`, `:576`). The check sentences, remediations, availability reasons and wire errors stay as the daemon sends them, as accepted.
- **Package boundaries hold.** `nodes` and `inspectors` each got their own `dataFieldWords.ts`; neither imports the canvas or the domain, and `domain` and `contracts` do not import `@prometheon/ui`. No LANGUAGE commit changed a `package.json`, a `tsconfig` or the lockfile.

### 3. The merge of dev (45633f70)

The resolution is right in all four files. Dev's behaviour is kept and nothing is dropped.

- **`SettingsGeneralPanel.tsx`:** dev's side is taken. No keep-awake state, toggle or switch is left; the one switch is dev's, in the This computer panel. The file differs from dev's only by keys.
- **`GlobalCommandPalette.tsx`:** dev's Diagnostics item is kept with its test id and keywords, and its label is `shell.page.diagnostics`. The kinds of hit are the same, in the same order.
- **`AboutSection.tsx`:** both imports are kept, and so are dev's Diagnostics row and its button (translated later, in 9a7f72d5).
- **`builtinSections.ts`:** dev's `platform` and `about-diagnostics` search entries are kept, as getters like their neighbours.
- Outside the conflict regions the merge commit changes nothing.

### 4. The two dropped tests (f82a46d3)

Confirmed. `es.ts` is imported only by `packages/ui/src/i18n/index.tsx` and the two tests beside it. `@prometheon/ui` exports no `es`; it exports the `CATALOGS` table, and the one user outside the package reads `CATALOGS.en` (`KeyboardShortcutsModal.tsx:100`). After the commit `DiagnosticsPage.test.tsx` and `platformServicesPanel.test.tsx` are the same as dev's.

### Takes

1. **The keep-awake label is not dev's English.** `PlatformServicesPanel.tsx:121` reuses `settingsGeneral.keepAwake`, "Keep this machine awake while a session runs" (`en.ts:5016`). Dev wrote "Keep the computer awake while sessions run", and the hint below it says "The computer". `settingsGeneral.keepAwakeHint` (`en.ts:5017`) now has no user. A `platform.keepAwake` key with dev's wording fixes both.
2. **Two of the three live-region announcements are still English.** `FlowWorkbench.tsx:196` and `:202`, with the word tables at `:181-186`: "The run finished.", "Turn “X” is waiting for you." Fix 3 translated the third, as asked. A Spanish screen-reader user hears the other two in English. Line C.
3. **Six test files gained Spanish assertions after the review and keep them**, through the `es` locale, not through an import: `validationWords.test.ts:14` and `:38`, `expandedPipelineCanvas.test.tsx:97`, `promptLab.test.tsx:120`, `launchFormHelpers.test.ts:123`, `recentlyDeleted.test.tsx:175`, `dataContractEditor.test.tsx:150`. The ruling asked for the Fix 2 one. They move with the language at the repo split, as do the 45 test files that already asserted Spanish at c0deddad.
4. **Spanish wording, three small points** (`es.ts`).
   - `:5911` `validation.pin_field_unknown` says "El valor fijado", while the dialog where these are edited says "indicador" (`flowPins.*`, `:5226-5232`).
   - `:5944` and `:5946` write "Ronda" and "Rondas" with a capital inside a sentence; the launch summary and about 100 other keys write "ronda".
   - `:5897` and `:5902` add two more keys that keep "asset" where 42 keys say "recurso" (already noted under Spanish quality).
5. **Prompt Lab's label field shows the saved English default.** After a save with an empty label, `PromptLabPage.tsx:325` puts "Variant 2" into the field (`:312`) while the select beside it says "Variante 2". Also, a label the person typed as "Case 3" is shown as "Caso 3" (`labLabels.ts:9`). Both are display only.
6. **`dataFieldText` exists three times:** `canvas/src/flows/dataFieldWords.ts`, `nodes/src/dataFieldWords.ts` and `inspectors/src/dataFieldWords.ts`. A new code fails the build in all three, so they cannot drift silently; one copy in `@prometheon/ui` would do.
7. **Two English strings in a screen VALID3 touched**, both older than c0deddad and not on the Line C list: `StepInspectorDrawer.tsx:924` (`label="what you asked for"`) and `:1005` (the placeholder "e.g. spec, cards, implementation").
