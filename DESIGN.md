# ZetLauncher Design Direction

Reading this as: desktop PC game library launcher for multi-store players, in a grounded matte-charcoal precision utility style, dial ENERGY 1 / RHYTHM 2 / MOTION 1.

## Identity & Principles
- **Product:** ZetLauncher (`v0.1`), unified desktop launcher for Steam (`STM`), Epic Games (`EPC`), and standalone executables (`EXT`) with AMD frame telemetry.
- **Surface Discipline:** Grounded matte-dark charcoal tonal steps with zero glassmorphism, zero neon gradients, and zero ambient glow. Depth comes from surface luminance steps and `1px solid rgba(255, 255, 255, 0.06)` borders.
- **Single Crisp Accent:** Off-white `#e5e7eb` with `#121316` ink marks only the primary `Play` action, the active poster selection ring, and keyboard `:focus-visible` outlines.
- **Identity Motif:** Compact mineral platform tags (`STM`, `EPC`, `EXT`) paired with right-aligned `tabular-nums` monospace telemetry (`192h · 60 fps`) recur across poster captions, sortable table rows, and the inspector header.

## Tokens & Contrast
- `--bg-window: #121316` (outer window chrome, header bar, bottom status strip)
- `--bg-panel: #181a20` (left sidebar filter rail, right inspector panel, modal dialogs)
- `--bg-surface: #20232b` (poster cards, stat tiles, controls)
- `--bg-hover: #272b35` (interactive hover state)
- `--bg-inset: #101115` (search field, executable/args inputs, table header well)
- `--tag-stm: #6c8ea8`, `--tag-epc: #b8b8b2`, `--tag-ext: #b86b5e` with `#101115` label ink (all verified >= 4.76:1 WCAG AA contrast).

## Decision Log (One-Line Reasons, R-31)
- **Palette:** Tonal charcoal steps (`#101115` to `#272b35`) prevent eye fatigue in dim gaming rooms and keep cover artwork colors accurate without competing UI chroma.
- **Fixed Matte-Dark Theme (R-21 / Owner Choice):** Kept as an intentional desktop game-launcher identity rather than adding a built-in light toggle, while loading user overrides from `<app_config_dir>/custom.css` after `src/styles.css`.
- **Accent (`#e5e7eb`):** High-contrast neutral off-white (`15:1` on `#121316`) highlights the selected game and primary launch button without favoring any storefront's brand color.
- **Platform Pills (`STM`, `EPC`, `EXT`):** Desaturated mineral hues (`#6c8ea8`, `#b8b8b2`, `#b86b5e`) with dark `#101115` ink identify game sources at a glance while meeting WCAG AA normal-text contrast.
- **Typography:** `"Segoe UI", "Inter", system-ui, sans-serif` aligns with native desktop OS legibility, while `"JetBrains Mono", "Cascadia Mono", monospace` with `tabular-nums` aligns hours, FPS columns, and file paths vertically.
- **Sidebar Group Headings (`LIBRARY`, `PLATFORMS`, `UTILS`) (R-06 / R-37 Owner Override):** Kept in compact uppercase (`0.72rem`, `0.05em` tracking) per owner direction to separate non-interactive rail group headers visually from clickable sentence-case filter buttons (`All Games`, `Favorites`, `Steam`).
- **Data Honesty (R-17 / R-38):** Inside the Tauri desktop shell, ZetLauncher starts directly from embedded SQLite (`zetlauncher.db`) and real scanned Steam/Epic manifests; `INITIAL_GAMES` loads only as a browser-preview fallback outside Tauri and is explicitly marked `[DEMO]` in both the bottom status strip and pane header.
- **Layout:** Three-pane desktop workbench (Sidebar filters -> Poster/Table browser -> Inspector) keeps filtering, browsing, and launch configuration visible without page navigation, collapsing cleanly to a 2-pane tablet view (`< 1120px`) and single-column mobile layout (`< 760px`) with explicit drawer close buttons and `>= 44px` touch targets.
- **Radius Scale:** `10px` on panels, cards, and primary buttons softens dense desktop chrome, paired with `7px` on inner inputs and `4px` on platform tags to preserve control hierarchy.
- **Poster Fallback Artwork:** Pure geometric architectural vector plates give unscanned or custom executables distinct visual silhouettes without low-contrast SVG text or duplicating the `.poster-caption` title.
- **Inspector Banner:** Blurred, darkened cover art (`brightness(0.38)`) behind a solid linear scrim to `#181a20` echoes the selected game's palette while preserving `>10:1` title contrast.
- **Elevation Shadow (`--shadow-overlay`):** Drop shadow is omitted on cards and panels so surfaces sit grounded, and reserved solely for floating modals, the `More` menu popover, and slide-over drawers.
- **Icons:** Custom 16px orthogonal stroke glyphs represent concrete desktop actions (folder, eye-off, sync arrows, grid/list, pin, window controls) with zero decorative icons.
- **Motion (Dial 1):** Instant `120ms` background/border hover transitions and a finite sync rotation only while actively syncing keep the launcher responsive and free of perpetual motion.
