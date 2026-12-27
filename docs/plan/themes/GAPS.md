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
