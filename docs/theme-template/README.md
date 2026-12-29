# Prometheon Theme Template

A token-only starter pack derived from `kiln`: colors, font stacks, weights, tracking, type scale, radii, density, control heights, elevations, motion, effects, shell lengths, and `terminal.scheme`. It bundles no font files, images, sounds, icons, vectors, part styles, or layout overrides.

## Quick start

1. Copy this folder into your own repo (for example `../themes/my-theme/`).
2. Edit `prometheon-theme.json`: change `id`, `name`, `description`, and `author`.
   - `id` must match `^[a-z][a-z0-9_-]{1,39}$` and cannot be a reserved ID (`base`, `default`, `safe`, `system`, `light`, `dark`) or a Windows device name.
3. Edit `theme.json`. Point your editor at `definitions/theme.schema.json` for completion and structure checks.
   - If you remove `tokens.shared.font`, also remove `"fonts"` from `touches`.
   - If you add `parts`, `slots`, `graph`, `terminal`, `icons`, `vectors`, or assets, update `touches` to match what the pack actually contains (see [`docs/THEMES.md`](../THEMES.md)).
4. Check and pack with `flow-daemon`:

```sh
flow-daemon theme check . --strict
flow-daemon theme pack . -o my-theme.prometheon-theme-pack.json
```

See [`docs/THEMES.md`](../THEMES.md) for the full contract, safety rules, authoring tools, visual comparison workflow, and headless install steps.
