# Track C — Design System, Themes & Layout Consistency Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Repair missing theme tokens, light-theme contrast failures, unlayered `<select>` overrides, clipped `MetricInfoTip` popovers, duplicate `<h1>`s, and layout reflow/scrollbar glitches across all themes and layouts.

**Architecture:** 4 targeted CSS and layout-shell tasks in `panel/frontend/src`. No full CSS token rewrite and no monolith splitting — fix root causes in `index.css`, `FieldHelp.tsx`, `SiteWorkspaceShell` consumers, and the 3 layout shells (`CommandLayout`/`GlassLayout`/`AtlasLayout`) + `ServiceReadinessBanner`.

**Tech Stack:** Tailwind CSS v4 (`@import "tailwindcss"`, `@theme`, `@layer base`), React 19 (`createPortal`), TypeScript, Vite, Vitest 5.1.1 (`react-dom/server`).

**Spec:** `docs/superpowers/specs/2026-12-17-public-readiness-polish-design.md` (§6 Track C)

## Global Constraints

- `FieldHelp.tsx` `InfoTip` (backed by `FIELD_GUIDANCE`) stays untouched; only update `MetricInfoTip`.
- `MetricInfoTip` must remain SSR-safe (`typeof document !== "undefined"`) so Vitest `react-dom/server` tests never throw.
- Preserve all existing themes (`terminal`, `midnight`, `ember`, `arctic`, `clean`) and layouts (`command`, `glass`, `atlas`).
- Never commit `panel/frontend/tsconfig.tsbuildinfo`.

## Review Focus

1. **`MetricInfoTip` near bottom-right corner inside an `overflow-hidden` card** — must portal to `document.body`, flip both left and upward when viewport space is insufficient, and avoid SSR crash when `document` is absent. *(Pinned in Task 2)*
2. **`clean` light theme input borders vs. card dividers** — `input`/`select`/`textarea` keep `3:1+` `--dp-input-border` (`#64748b`), while cards keep subtle `#e2e8f0` borders and `border-b`-only tab bars do not get rounded corners. *(Pinned in Task 1)*
3. **Compact `<select>` beside `py-1.5` inputs and `rounded-r-lg` suffix selects** — `@layer base` must let Tailwind v4 `py-1.5` and `rounded-r-lg` win. *(Pinned in Task 1)*
4. **Embedded `WordPress.tsx` inside `SiteDetail` vs. standalone `!embedded`** — embedded renders zero duplicate `<h1>`/`SiteThumbnail`/`Visit Site`; standalone wraps in `SiteWorkspaceShell`. *(Pinned in Task 3)*
5. **`GlassLayout` hover expansion on narrow/desktop screens** — `md:fixed` sidebar overlay must not shift `<main>` horizontally and must stay above content without covering modals (`z-30` < `Modal` `z-50`). *(Pinned in Task 4)*

## File Structure

- `panel/frontend/src/index.css` — add missing `@theme` tokens (`warn-300`, `dark-750`, `danger-950`, `accent-950`), fix `clean`/`arctic` light-theme rules + 5 double-escaped selectors + readable `emerald-300`/`amber-300`/`red-300` overrides, move `select` block inside `@layer base`, add `.scrollbar-none`/`.no-scrollbar`.
- `panel/frontend/src/pages/Settings.tsx:948-956`, `panel/frontend/src/components/{DesktopMailCatcher.tsx,DirectoryDbSelector.tsx}`, `panel/frontend/src/pages/Sites.tsx:1560-1568` — replace hardcoded dark-only `text-white` / `text-rust-200` / `text-accent-200` where broken on light themes.
- `panel/frontend/src/components/FieldHelp.tsx:137-249` — portal `MetricInfoTip` via `createPortal` with fixed viewport positioning, horizontal + vertical flip, and scroll/resize close.
- `panel/frontend/src/pages/Dashboard.tsx:825-835`, `panel/frontend/src/pages/WordPress.tsx:1050-1240`, `panel/frontend/src/pages/{Files,Backups,Deploy,Crons}.tsx`, `panel/frontend/src/pages/{Logs,System,WordPressToolkit,Mail,Settings,Security,Dns}.tsx` — header/shell consistency, single `<h1>`, Desktop `Files` fallback path, loading-state `.page-header`.
- `panel/frontend/src/components/{GlassLayout.tsx,AtlasLayout.tsx,ServiceReadinessBanner.tsx}` — overlay hover sidebar, collapsed badge compaction, topbar scrollbar hiding, compact collapsed banner without blank 34px strip.

---

### Task 1: Missing `@theme` Tokens, Light-Theme Contrast, `@layer base` `<select>` & Scrollbar Utilities

**Files:**
- Modify: `panel/frontend/src/index.css:20-50,485-555,615-635,790-885,1240-1275`
- Modify: `panel/frontend/src/pages/Settings.tsx:948-956`
- Modify: `panel/frontend/src/components/DesktopMailCatcher.tsx:385-450`
- Modify: `panel/frontend/src/pages/Sites.tsx:1560-1568`
- Modify: `panel/frontend/src/components/DirectoryDbSelector.tsx:262-270`
- Test: `panel/frontend/src/__tests__/themeCss.test.ts` (create)

**Interfaces:**
- Produces: CSS variables `--color-warn-300`, `--color-dark-750`, `--color-danger-950`, `--color-accent-950`; utilities `.scrollbar-none`, `.no-scrollbar`.

- [ ] **Step 1: Write failing CSS integrity test**
  Create `panel/frontend/src/__tests__/themeCss.test.ts` reading `panel/frontend/src/index.css` via `fs.readFileSync` and asserting:
  - `@theme` defines `--color-warn-300`, `--color-dark-750`, `--color-danger-950`, `--color-accent-950`.
  - No double-escaped attribute selectors (`\\/` or `\\[`) remain.
  - `.scrollbar-none` and `.no-scrollbar` are defined.
  - The top-level `/* Native select */` `select {` rule appears inside `@layer base { ... }` (not after its closing brace).
- [ ] **Step 2: Run test to verify failure**
  Run: `npm --prefix panel/frontend test -- --run src/__tests__/themeCss.test.ts`
  Expected: FAIL.
- [ ] **Step 3: Apply `index.css` and light-theme color fixes**
  - Add `--color-warn-300: #f3c66f;`, `--color-dark-750: #1b2230;` (matching repo's `dark-700`/`dark-800` midpoint), `--color-danger-950: #2b0b0b;`, `--color-accent-950: #1e1b4b;` in `@theme`, plus matching light-theme values inside `[data-theme="clean"]` / `[data-theme="arctic"]` blocks.
  - In `clean` theme: change `[class*="border-dark-"]` rule to exclude `:is(input, select, textarea)` so `--dp-input-border` (`#64748b`) stays intact; scope `button[class*="border-dark-"]` background override to exclude `:not([aria-pressed="true"]):not([aria-selected="true"]):not([class*="bg-rust-"]):not([class*="bg-accent-"])`; prevent `border-b`-only dividers from gaining `border-radius: var(--radius-lg)`.
  - Fix the 5 dead double-escaped selectors around lines 546, 859, 863, 869, 874.
  - Add readable light-theme text overrides for `text-emerald-300`, `text-amber-300`, `text-amber-200`, `text-red-300`, `bg-red-950*`, `bg-emerald-950*` (and replace `text-white` on `bg-blue-500/5` in `Settings.tsx:951,953` with `text-dark-50`, and `text-rust-200`/`text-accent-200` on light surfaces with `text-rust-400`/`text-accent-400` in `DesktopMailCatcher.tsx`, `Sites.tsx`, `DirectoryDbSelector.tsx`).
  - Move `select`, `select:focus`, `input::placeholder`, `textarea::placeholder` inside `@layer base { ... }`.
  - Add `.scrollbar-none` and `.no-scrollbar` utility rules (`scrollbar-width: none; -ms-overflow-style: none;` and `::-webkit-scrollbar { display: none; }`).
- [ ] **Step 4: Run test + build**
  Run: `npm --prefix panel/frontend test -- --run src/__tests__/themeCss.test.ts && npm --prefix panel/frontend run build`
  Expected: PASS.
- [ ] **Step 5: Commit**
  ```bash
  git add panel/frontend/src/index.css panel/frontend/src/pages/Settings.tsx panel/frontend/src/components/DesktopMailCatcher.tsx panel/frontend/src/pages/Sites.tsx panel/frontend/src/components/DirectoryDbSelector.tsx panel/frontend/src/__tests__/themeCss.test.ts
  git commit -m "fix(theme): define missing tokens, fix light-theme contrast, layer select CSS, add scrollbar utilities"
  ```

---

### Task 2: Portalled `MetricInfoTip` with Vertical & Horizontal Auto-Flip

**Files:**
- Modify: `panel/frontend/src/components/FieldHelp.tsx:1,137-249`
- Test: `panel/frontend/src/__tests__/MetricInfoTip.test.tsx` (create)

**Interfaces:**
- Produces: `computePopoverPosition(rect: { top: number; bottom: number; left: number; right: number }, viewport: { width: number; height: number }, panelSize: { width: number; height: number }) -> { top: number; left: number; placement: "bottom" | "top" }`.
- Preserves existing `MetricInfoTipProps` signature unchanged.

- [ ] **Step 1: Write failing unit tests**
  Create `panel/frontend/src/__tests__/MetricInfoTip.test.tsx` testing:
  - `computePopoverPosition` places below/left-aligned when space allows (`placement: "bottom"`).
  - Flips to `placement: "top"` when `rect.bottom + panelSize.height + 16 > viewport.height` and room exists above.
  - Clamps `left` inside `[12, viewport.width - panelSize.width - 12]` when near right edge.
  - SSR `renderToString(<MetricInfoTip label="X" description="Y" />)` succeeds without throwing and renders the `(i)` button with `aria-label="Explain X"`.
- [ ] **Step 2: Run test to verify failure**
  Run: `npm --prefix panel/frontend test -- --run src/__tests__/MetricInfoTip.test.tsx`
  Expected: FAIL (`computePopoverPosition` not exported).
- [ ] **Step 3: Portal `MetricInfoTip` in `FieldHelp.tsx`**
  Import `createPortal` from `"react-dom"`. Export `computePopoverPosition`. Store `pos: { top: number; left: number } | null` computed in `useLayoutEffect` from `btnRef.current.getBoundingClientRect()` (measuring `panelRef.current?.offsetHeight ?? 180` and width `304`). Close on window `scroll` (capture `true`) and `resize` while open (and keep outside-click check checking both `wrapRef` and `panelRef` since the portal lives on `document.body`!). Render the popover via `open && typeof document !== "undefined" ? createPortal(<div ref={panelRef} style={{ position: "fixed", top: pos.top, left: pos.left, zIndex: 60 }} ... />, document.body) : null`. Leave `InfoTip` completely untouched.
- [ ] **Step 4: Run tests + build**
  Run: `npm --prefix panel/frontend test -- --run src/__tests__/MetricInfoTip.test.tsx src/__tests__/SiteWorkspaceShell.test.tsx && npm --prefix panel/frontend run build`
  Expected: PASS.
- [ ] **Step 5: Commit**
  ```bash
  git add panel/frontend/src/components/FieldHelp.tsx panel/frontend/src/__tests__/MetricInfoTip.test.tsx
  git commit -m "fix(ui): portal MetricInfoTip to document.body with vertical and horizontal auto-flip"
  ```

---

### Task 3: Header, `<h1>`, Embedded `WordPress` & Loading-State Consistency

**Files:**
- Modify: `panel/frontend/src/pages/Dashboard.tsx:825-835,1840-1850`
- Modify: `panel/frontend/src/pages/WordPress.tsx:1050-1240`
- Modify: `panel/frontend/src/pages/{Files,Backups,Deploy,Crons}.tsx` (inner `<h1>` → `<h2>`; `Files.tsx:733` Desktop fallback path)
- Modify: `panel/frontend/src/pages/{Logs,System,WordPressToolkit,Mail,Settings,Security,Dns}.tsx` (`.page-header` adoption + loading skeleton headers)
- Modify: `panel/frontend/src/components/DesktopMailCatcher.tsx:290-355` (`.page-header` styling parity)
- Test: `panel/frontend/src/__tests__/SiteWorkspaceShell.test.tsx` (verify single `<h1>` pattern) + regex check on `Files`/`Backups`/`Deploy`/`Crons` having no second `<h1>`.

- [ ] **Step 1: Write failing header-consistency test**
  In `panel/frontend/src/__tests__/themeCss.test.ts` (or a new `src/__tests__/layoutConsistency.test.ts`), assert `Files.tsx`, `Backups.tsx`, `Deploy.tsx`, and `Crons.tsx` contain zero `<h1` tags (since `SiteWorkspaceShell` owns the page's sole `<h1>`), and `Files.tsx` does not use `` `/var/www/${`` unconditionally on Desktop.
- [ ] **Step 2: Run test to verify failure**
  Run: `npm --prefix panel/frontend test -- --run src/__tests__/layoutConsistency.test.ts`
  Expected: FAIL.
- [ ] **Step 3: Standardize headers, `<h1>`s, `WordPress.tsx`, and loading states**
  - `Dashboard.tsx`: Move `.page-header` outside the `p-4 sm:p-6 lg:p-8` wrapper (wrap only the body below it in `p-4 sm:p-6 lg:p-8`) so sticky `.page-header` sits flush with edges.
  - `WordPress.tsx`: Wrap the `!embedded` branch (`L1052–1065`) in `SiteWorkspaceShell` (`activeSection="wordpress"`). Inside the main render, hide `SiteThumbnail`, the inner `<h1>`, and the inner **Visit Site** link when `embedded` is true (keeping a compact `<h2>` only when `!embedded` is already rendered by `SiteWorkspaceShell`, so zero duplicate `<h1>`). Replace the `<div onClick>` at L1133–1138 with `<button type="button">`.
  - `Files.tsx`, `Backups.tsx`, `Deploy.tsx`, `Crons.tsx`: Change inner `<h1>` to `<h2>` (`text-base font-semibold`). In `Files.tsx:733`, show `site?.root_path || (desktop ? "Site root" : `/var/www/${domain}`)`.
  - Standardize `Logs.tsx`, `System.tsx`, `WordPressToolkit.tsx`, `DesktopMailCatcher.tsx` headers and the loading states of `Mail.tsx`, `Settings.tsx`, `Security.tsx`, `Dns.tsx`, `WordPressToolkit.tsx` to use `.page-header` / `.page-header-title` / `.page-header-subtitle` so loading never flashes a tiny mono header. Normalize stray `rounded-xl` / `border-dark-800` outer cards in those modified blocks to `rounded-lg border-dark-600` (keeping `DesktopMailCatcher` 3-pane frame crisp).
- [ ] **Step 4: Run tests + build**
  Run: `npm --prefix panel/frontend test -- --run && npm --prefix panel/frontend run build`
  Expected: PASS.
- [ ] **Step 5: Commit**
  ```bash
  git add panel/frontend/src/pages/ panel/frontend/src/components/DesktopMailCatcher.tsx panel/frontend/src/__tests__/layoutConsistency.test.ts
  git commit -m "style(ui): unify page-header/loading states, fix Dashboard sticky header and duplicate h1/WordPress shell"
  ```

---

### Task 4: `GlassLayout` Hover Overlay, `AtlasLayout` Scrollbar & `ServiceReadinessBanner` Collapsed Strip

**Files:**
- Modify: `panel/frontend/src/components/GlassLayout.tsx:70-80,150-170,255-280,330-355`
- Modify: `panel/frontend/src/components/AtlasLayout.tsx:95-115`
- Modify: `panel/frontend/src/components/ServiceReadinessBanner.tsx:125-170`
- Test: `panel/frontend/src/__tests__/ServiceReadinessBanner.test.tsx`

- [ ] **Step 1: Read exact lines of `GlassLayout.tsx`, `AtlasLayout.tsx`, and `ServiceReadinessBanner.tsx`**
  Confirm sidebar wrapper classes, `<main>` offset (or `LayoutShell.tsx` flex structure), and `ServiceReadinessBanner.tsx` collapsed branch.
- [ ] **Step 2: Write failing test for `ServiceReadinessBanner` collapsed layout**
  Update `panel/frontend/src/__tests__/ServiceReadinessBanner.test.tsx` verifying the collapsed/healthy pill uses compact fixed/floating positioning (does not emit a full-width `w-full` `border-b` bar in normal flow).
- [ ] **Step 3: Implement layout fixes**
  - `GlassLayout.tsx`: Change desktop sidebar rail from `md:relative` to `md:fixed md:inset-y-0 md:left-0 z-30` (expanding `md:w-16` → `md:w-56` on hover as an overlay with subtle shadow when hovered) and add a non-expanding `md:pl-16` wrapper/spacer for the content area so `<main>` never shifts horizontally by 160px. Hide numeric monitoring count pills when `!expanded` (render a tiny `w-2 h-2 rounded-full` indicator dot on the icon instead so icons never clip).
  - `AtlasLayout.tsx`: Keep `scrollbar-none` (now defined in `index.css`) on the horizontal `<nav>` and ensure clean `items-center overflow-x-auto whitespace-nowrap` padding so no scrollbar appears inside the 56px topbar.
  - `ServiceReadinessBanner.tsx`: When all services are ready and the popover is collapsed, render the status pill as a compact `fixed bottom-3 right-3 z-30` (or `top-2.5 right-4` non-blocking pointer-events-auto) chip instead of a ~34px full-width strip above sticky `.page-header`. Keep the elevated top alert banner in normal flow when any service is `starting` or `offline`.
- [ ] **Step 4: Run tests + build**
  Run: `npm --prefix panel/frontend test -- --run && npm --prefix panel/frontend run build`
  Expected: PASS.
- [ ] **Step 5: Commit**
  ```bash
  git add panel/frontend/src/components/GlassLayout.tsx panel/frontend/src/components/AtlasLayout.tsx panel/frontend/src/components/ServiceReadinessBanner.tsx panel/frontend/src/__tests__/ServiceReadinessBanner.test.tsx
  git commit -m "fix(layout): eliminate GlassLayout hover reflow, AtlasLayout scrollbar, and empty ServiceReadinessBanner strip"
  ```
