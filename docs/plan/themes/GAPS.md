# EPC-025 contract gaps and row amendments (orchestrator log)

| From | Gap | Ruling |
|---|---|---|
| NAV-01 | Rail "icon over label" and dock labels need a third item drawing; section files aren't owned by NAV-04/05 | NAV-04 also owns `shell/nav/navPageMeta.tsx`, `NavPrimaryItems.tsx`, `NavPluginPages.tsx` and adds `labels: 'beside' \| 'under' \| 'none'` to `NavSectionProps`; NAV-05 (later wave) uses it |
| NAV-01 | Top bar "More" overflow and tab styling | Inside NAV-03's own files; NAV-03 may add props to section files only via the NAV-04 extension above, so NAV-03 renders overflow itself |
| NAV-01 | brief.py doesn't know EPC-025 rows, so gate scope/size check is skipped | Accepted for now; reviewer checks scope and size per wave |
| ENGINE-01 | CSS var naming for token refs (incl. `{custom.*}`), shadow/gradient JSON shapes, bounds (plan over spec), one unit per length property, vectors.json viewBox format | Sent to CONTRACT-01 (in flight) to record in `theme-contract.json`; ENGINE-02/05 consume |
| ENGINE-01 | theme_values.rs is 1,578 + 526 test lines (row `[size-ok]`) | Accepted; reviewer reads it in full |
| TOKENS-01 | Token names, two easings, Tailwind default shadows not themable, control heights vs density, picked values | Sent to CONTRACT-01 (in flight): adopt TOKENS-01 names; shadow tokens; control heights follow density |
| TOKENS-01 | capture.sh daemon read ~/.gitconfig: captures showed the user's git name/email | Fixed on dev: stand-in GIT_CONFIG_GLOBAL in capture.sh. Old captures in scratchpad stay local, never shared |
| WAVE1-A fix check | arc slack 0.001 is absolute; ENGINE-02 should hold viewBox sizes to a sane range and count segments against the file cap | Carry into ENGINE-02 brief |
| CONTRACT-01 | Radial gradient needs `size:[w,h]` (1–200%) and `at` −50..150 to express today's `--ambient` | ENGINE-02 extends `theme_values` gradient parsing accordingly |
| CONTRACT-01 | 10 protected surfaces have `files: []` until built; AlertDialog listed in ShadcnOverlays.tsx (moves with PARTS-08); emergency stop moved by NAV-01 to `shell/nav/NavFooterActions.tsx` | Each building task adds its file to `protected`; orchestrator updates the PARTS-08 and NAV-01 paths after merge |
| CONTRACT-01 | 50 contract variables have no CSS yet (elevation-2xs..md, blur, saturate-glass, font weight/variation/tracking/min-px, term-scheme, avatar-foreground) | TOKENS-03 / BASE-01 define them |
| CONTRACT-01 | Gaps: heading sizes between body and display; ink/fill per part for ENGINE-06; no avatar contrast pair; focus ring and line-height not themable; icon names need a source after ICONS-01 | Contract v1.1 edit by orchestrator before ENGINE-06 / ICONS-01 |
| WAVE1-B | `--shadow-*` aren't run-time (real names `--elevation-*`); `--selection`, `--scrollbar`, Tailwind `--default-*` resolve on root so locked/preview scopes must repeat them; test gaps (hex in host rule, transition defaults, dropped `@theme reference` token); BASE-01 counts are 132/84; DESIGN.md §2.2 says `@theme inline` | TOKENS-03 brief carries these; DESIGN.md wording at BASE-02 |
| ALTS-01 | Added BuilderStarter.tsx and FlowsSection.tsx (not in row) as plain moves | Accepted by orchestrator |
| LINEC fix check | `PluginRunReservation.reads_records` missing: follow-ups could read records under a confirmation that counted none; also refuse/reserve `plugins` changes on follow-ups | Contracts step before C4 |
| KIT-01 | Theme route body shapes assumed from spec §6.5/§6.9 (preview, install, PATCH appearance.theme_pack, `data-theme-pack`); keep-or-revert prompt needs a test id to dismiss in captures; driver relies on `nav-item-settings` and `settings-nav-orchestrator` ids; seed raises global_max_workers to 12; two extra sessions | PACK-02/03 confirm shapes; APPEARANCE-02 adds a dismiss test id; NAV tasks keep the two ids |
| KIT-01 | Screen 05: brief says live Turn view, kiln draws a running flow in the editor with the terminal drawer | KIT-01 review fixes the definitive mapping across all six proposals |
| ALTS-01 review | ALTS-02 must keep BuilderStarter and FlowsSection mounted in one place across layouts (state resets otherwise); NewProjectForm.tsx 495 lines | Carry into ALTS-02 brief |
