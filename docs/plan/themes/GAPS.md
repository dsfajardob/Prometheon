# EPC-025 contract gaps and row amendments (orchestrator log)

| From | Gap | Ruling |
|---|---|---|
| NAV-01 | Rail "icon over label" and dock labels need a third item drawing; section files aren't owned by NAV-04/05 | NAV-04 also owns `shell/nav/navPageMeta.tsx`, `NavPrimaryItems.tsx`, `NavPluginPages.tsx` and adds `labels: 'beside' \| 'under' \| 'none'` to `NavSectionProps`; NAV-05 (later wave) uses it |
| NAV-01 | Top bar "More" overflow and tab styling | Inside NAV-03's own files; NAV-03 may add props to section files only via the NAV-04 extension above, so NAV-03 renders overflow itself |
| NAV-01 | brief.py doesn't know EPC-025 rows, so gate scope/size check is skipped | Accepted for now; reviewer checks scope and size per wave |
