# Track D — Everyday Ergonomics, Safety & Explainability Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Close every remaining safety, accessibility, workflow-clutter, and explainability gap across Desktop and Cloud — confirmed deletes, zero native browser dialogs, modal-based site creation, live Command Palette, accessible `Apps` modals, and `MetricInfoTip` coverage across all remaining pages.

**Architecture:** 4 self-contained frontend tasks in `panel/frontend/src`. Extract only `CreateSiteModal.tsx` (wrapping `Sites.tsx`'s existing create form state inside `Modal.tsx`) and a tiny `formatShortcut` helper in `utils/desktop.ts`; migrate `Apps.tsx`'s 11 hand-rolled modals onto `Modal.tsx` without changing app business logic.

**Tech Stack:** React 19, TypeScript, Vite, Tailwind CSS v4, Vitest 5.1.1 (`react-dom/server`).

**Spec:** `docs/superpowers/specs/2026-12-17-public-readiness-polish-design.md` (§6 Track D)

## Global Constraints

- Reuse existing primitives: `Modal.tsx`, `ConfirmDialog.tsx`, `MetricInfoTip` (`FieldHelp.tsx`, portalled in Track C), and `useCopyToClipboard.ts`.
- Keep zero native `window.alert` / `window.confirm` / `window.prompt` calls across `panel/frontend/src/`.
- Do not change the `POST /sites` provisioning payload shape when moving `Sites.tsx`'s create form into `CreateSiteModal.tsx`.
- Never commit `panel/frontend/tsconfig.tsbuildinfo`.

## Review Focus

1. **`DesktopMailCatcher` keyboard Delete & Clear Inbox safety** — pressing Clear Inbox must open `ConfirmDialog` (not delete immediately), and per-row Delete must be focusable via Tab (`opacity-0 group-hover:opacity-100 focus-within:opacity-100 focus-visible:opacity-100`, not `display: none`). *(Pinned in Task 1)*
2. **`DesktopMailCatcher` at 1024px–1279px beside a 256px sidebar** — 3-pane `xl:grid-cols-12` kicks in at `1280px+`; below `xl`, render a 2-pane layout with a compact folder selector row so panes aren't crushed to 120px. *(Pinned in Task 1)*
3. **Clipboard copy over plain HTTP (no `navigator.clipboard`)** — `Mail.tsx` and `Prerequisite.tsx` use `useCopyToClipboard` (which has the textarea `execCommand` fallback) and show inline selectable fallback text on failure instead of `window.prompt`. *(Pinned in Task 1)*
4. **`CommandPalette` with Caps Lock (`Shift+K` / `"K"`) and offline API** — `e.key.toLowerCase() === "k"` opens the palette, and a failed `/sites` or `/databases` fetch silently keeps static routes/actions working with no crash. *(Pinned in Task 3)*
5. **Desktop onboarding step independence** — `"Manage PHP & Router settings"` must not reuse `sites.total > 0` (check whether `default_php_version` is set or user has visited/configured PHP or `installed` PHP count `> 0`), and `"/backups"` links cleanly when 0 sites exist. *(Pinned in Task 2)*

## File Structure

- `panel/frontend/src/components/DesktopMailCatcher.tsx` — `ConfirmDialog` for Clear Inbox, keyboard-reachable Delete, `<section>` replacing nested `<main>`, `xl:grid-cols-12` responsive 3-pane.
- `panel/frontend/src/components/Sidebar.tsx:268-276` — `focus-visible:opacity-100` on logout button.
- `panel/frontend/src/pages/{Alerts.tsx,WebhookGateway.tsx,Mail.tsx}`, `panel/frontend/src/components/Prerequisite.tsx` — replace `confirm()` / `window.prompt()`.
- `panel/frontend/src/components/CreateSiteModal.tsx` (create), `panel/frontend/src/pages/Sites.tsx:1005-1945` — modal create flow, remove duplicate `.test`/`.local` `<select>` and duplicate **Scan Local Folders**, fix Desktop copy.
- `panel/frontend/src/pages/Dashboard.tsx:1175-1266` — Desktop onboarding copy, links, independent check, brand name, rounded cards.
- `panel/frontend/src/utils/desktop.ts` — add `isMacPlatform()` / `getCommandShortcutLabel()`.
- `panel/frontend/src/components/{CommandPalette.tsx,CommandLayout.tsx,Sidebar.tsx,GlassLayout.tsx,AtlasLayout.tsx}` — live sites/databases/actions search, case-insensitive `k`, OS-aware badge.
- `panel/frontend/src/pages/Apps.tsx:2145-3855` — migrate 11 hand-rolled modals onto `Modal.tsx`.
- `panel/frontend/src/pages/Updates.tsx:70-110` — error banner + Retry.
- `panel/frontend/src/pages/{WordPress,Databases,Security,Dns,Logs,Files,Backups,Deploy,Crons,Updates}.tsx` — add `MetricInfoTip` on key metrics/controls.

---

### Task 1: `DesktopMailCatcher` Safety/A11y/Responsive & Native Browser Dialog Removal

**Files:**
- Modify: `panel/frontend/src/components/DesktopMailCatcher.tsx:260-280,338-380,630-655`
- Modify: `panel/frontend/src/components/Sidebar.tsx:268-276`
- Modify: `panel/frontend/src/pages/Alerts.tsx:600-615`
- Modify: `panel/frontend/src/pages/WebhookGateway.tsx:160-175`
- Modify: `panel/frontend/src/pages/Mail.tsx:270-285`
- Modify: `panel/frontend/src/components/Prerequisite.tsx:67-92`
- Test: `panel/frontend/src/__tests__/DesktopMailCatcher.test.tsx`, `panel/frontend/src/__tests__/layoutConsistency.test.ts`

- [ ] **Step 1: Write failing tests**
  - In `DesktopMailCatcher.test.tsx`, assert rendered HTML contains **no** `<main` tag (uses `<section aria-label="Email viewer">`) and uses `xl:grid-cols-12`.
  - In `layoutConsistency.test.ts`, scan `panel/frontend/src/{pages,components}` (excluding `__tests__`) and assert zero occurrences of `window.confirm(`, `window.alert(`, `window.prompt(`, or bare `\bconfirm(`.
- [ ] **Step 2: Run tests to verify failure**
  Run: `npm --prefix panel/frontend test -- --run src/__tests__/DesktopMailCatcher.test.tsx src/__tests__/layoutConsistency.test.ts`
  Expected: FAIL.
- [ ] **Step 3: Apply fixes**
  - `DesktopMailCatcher.tsx`: Add `confirmClear` state; **Clear Inbox** sets `confirmClear = true` and renders `<ConfirmDialog title="Clear Local Inbox?" label="This permanently deletes all captured local emails." confirmLabel="Clear Inbox" tone="danger" onConfirm={handleClearAll} onCancel={() => setConfirmClear(false)} />`. Change per-row Delete from `hidden group-hover:inline-flex` to `inline-flex opacity-0 pointer-events-none group-hover:opacity-100 group-hover:pointer-events-auto group-focus-within:opacity-100 group-focus-within:pointer-events-auto focus-visible:opacity-100 focus-visible:pointer-events-auto`. Replace `<main className="...">` with `<section aria-label="Email viewer" className="...">`. Switch the 3-pane grid to `grid-cols-1 xl:grid-cols-12` (showing a compact folder `<select>` strip on `<xl` so 1024px–1279px windows get a roomy 2-pane `md:grid-cols-12` list + viewer).
  - `Sidebar.tsx:271`: Add `focus-visible:opacity-100` to the logout button.
  - `Alerts.tsx:607` & `WebhookGateway.tsx:166`: Replace `confirm()`/`window.confirm()` with `ConfirmDialog` (`tone="danger"`).
  - `Mail.tsx:280` & `Prerequisite.tsx:83`: Switch to `useCopyToClipboard` (which includes textarea `execCommand` fallback) and render a brief `"Copy failed — select manually"` / inline selectable fallback `<code>` instead of `window.prompt`.
- [ ] **Step 4: Run tests + build**
  Run: `npm --prefix panel/frontend test -- --run && npm --prefix panel/frontend run build`
  Expected: PASS.
- [ ] **Step 5: Commit**
  ```bash
  git add panel/frontend/src/components/DesktopMailCatcher.tsx panel/frontend/src/components/Sidebar.tsx panel/frontend/src/pages/Alerts.tsx panel/frontend/src/pages/WebhookGateway.tsx panel/frontend/src/pages/Mail.tsx panel/frontend/src/components/Prerequisite.tsx panel/frontend/src/__tests__/DesktopMailCatcher.test.tsx panel/frontend/src/__tests__/layoutConsistency.test.ts
  git commit -m "fix(a11y): confirm Clear Inbox, fix keyboard delete/nested main/1024px inbox, remove native browser dialogs"
  ```

---

### Task 2: `CreateSiteModal` Extraction, `Sites` Dedupe & Desktop Onboarding Polish

**Files:**
- Create: `panel/frontend/src/components/CreateSiteModal.tsx`
- Modify: `panel/frontend/src/pages/Sites.tsx:1005-1090,1135-1165,1205-1945`
- Modify: `panel/frontend/src/pages/Dashboard.tsx:1175-1266`
- Test: `panel/frontend/src/__tests__/SitesOnboarding.test.ts` (create)

**Interfaces:**
- Produces: `CreateSiteModal({ open, onClose, title, children }: { open: boolean; onClose: () => void; title?: string; children: ReactNode })` wrapping `Modal.tsx` with `size="xl"` (or `maxWidth="max-w-3xl"` matching `ModalProps`) and scrollable body.

- [ ] **Step 1: Inspect `Modal.tsx` props and `Sites.tsx` create-form boundaries (`L1200-1450`, `L1925-1945`)**
  Confirm exact `Modal` prop names (`open`, `onClose`, `title`, `size`/`className`) and check Desktop `Sites` form controls.
- [ ] **Step 2: Write failing static/SSR checks**
  Create `panel/frontend/src/__tests__/SitesOnboarding.test.ts` verifying `Dashboard.tsx` no longer contains `"Manage local SQLite databases"`, `"Welcome to DockPanel"`, or `"set up your server"` in the Desktop onboarding branch, and `Sites.tsx` imports `CreateSiteModal`.
- [ ] **Step 3: Implement `CreateSiteModal`, `Sites.tsx` cleanup & `Dashboard.tsx` onboarding**
  - Create `CreateSiteModal.tsx` wrapping `Modal.tsx` with a sticky footer/header-friendly scrollable container.
  - In `Sites.tsx`: wrap the `showCreate` inline form block inside `<CreateSiteModal open={showCreate} onClose={() => setShowCreate(false)} title="Create Site">...</CreateSiteModal>` so the site table remains above the fold. Remove the duplicate Desktop `.test`/`.local` `<select>` (`L1395-1404`), keeping the single suffix pill toggle (`L1349-1370`). Keep **Scan Local Folders** in the header (remove the duplicate banner button at `L1140-1161` when already in the header). Hide the `"All sites"` bulk checkbox when `filteredSites.length === 0`. Guard empty state (`L1935`) and runtime hint (`L1441-1442`) copy on `desktop` so Desktop mentions PHP, WordPress, Laravel, Node.js, and static sites (not Python/PHP-FPM/nginx).
  - In `Dashboard.tsx` Desktop onboarding (`L1179-1264`): replace `"Manage local SQLite databases"` → `"Manage local MariaDB or SQLite databases"`, change PHP step link to `/settings?tab=services` with an independent check (`phpConfigured || installedPhpCount > 0` instead of `sites.total > 0`), link backup step to `sites.total > 0 ? "/backups" : "/sites"`, replace hardcoded `"Welcome to DockPanel"` with `Welcome to ${brandName || "Re-DockPanel"}`, change subtitle on Desktop to `"Complete these steps to set up your local workspace."`, and upgrade sharp step cards / `text-[8px]` numbers to `rounded-lg` and `text-[10px]`.
- [ ] **Step 4: Run tests + build**
  Run: `npm --prefix panel/frontend test -- --run && npm --prefix panel/frontend run build`
  Expected: PASS.
- [ ] **Step 5: Commit**
  ```bash
  git add panel/frontend/src/components/CreateSiteModal.tsx panel/frontend/src/pages/Sites.tsx panel/frontend/src/pages/Dashboard.tsx panel/frontend/src/__tests__/SitesOnboarding.test.ts
  git commit -m "feat(ux): move Sites create form into CreateSiteModal, remove duplicate controls, fix Desktop onboarding"
  ```

---

### Task 3: Live `CommandPalette` Search & OS-Aware Shortcut Badge

**Files:**
- Modify: `panel/frontend/src/utils/desktop.ts`
- Modify: `panel/frontend/src/components/CommandPalette.tsx:1-200`
- Modify: `panel/frontend/src/components/{CommandLayout.tsx,Sidebar.tsx,GlassLayout.tsx,AtlasLayout.tsx}`
- Test: `panel/frontend/src/__tests__/CommandPalette.test.tsx` (create)

**Interfaces:**
- Produces: `getCommandShortcutLabel(platform?: string): "⌘K" | "Ctrl K"` in `utils/desktop.ts` and `isCommandPaletteShortcut(e: { key: string; metaKey: boolean; ctrlKey: boolean }): boolean` in `CommandPalette.tsx`.

- [ ] **Step 1: Write failing tests**
  Create `panel/frontend/src/__tests__/CommandPalette.test.tsx` testing:
  - `isCommandPaletteShortcut` returns `true` for `{ key: "k", ctrlKey: true, metaKey: false }`, `{ key: "K", ctrlKey: true, metaKey: false }`, and `{ key: "K", ctrlKey: false, metaKey: true }`; `false` without modifier or wrong key.
  - `getCommandShortcutLabel("MacIntel")` → `"⌘K"`, `getCommandShortcutLabel("Win32")` → `"Ctrl K"`, `getCommandShortcutLabel("")` → `"Ctrl K"`.
- [ ] **Step 2: Run test to verify failure**
  Run: `npm --prefix panel/frontend test -- --run src/__tests__/CommandPalette.test.tsx`
  Expected: FAIL.
- [ ] **Step 3: Implement live search & OS-aware badge**
  - `utils/desktop.ts`: Export `getCommandShortcutLabel(platform?: string)` checking `/mac|iphone|ipad/i.test(p)` safely for SSR.
  - `CommandPalette.tsx`: Export & use `isCommandPaletteShortcut` (`e.key.toLowerCase() === "k" && (e.ctrlKey || e.metaKey)`). When `open` transitions to `true`, fetch `/sites` and `/databases` (with `AbortController` and `.catch(() => {})` so offline failures never break static commands) and append grouped `"Sites"` (navigating to `/sites/${s.id}`), `"Databases"` (navigating to `/databases`), and `"Quick Actions"` (`Add Site` → `/sites?create=1` or `/sites`, `Open Local Inbox` → `/mail` on Desktop, `Components & Updates` → `/system?tab=updates` on Desktop). Cache fetched results in component ref for 30s to avoid spamming on rapid open/close.
  - Update `Sites.tsx` to auto-open `CreateSiteModal` when `?create=1` is present in query string (clearing the param afterward).
  - Replace hardcoded `Ctrl K` badge in `CommandLayout.tsx:82`, `Sidebar.tsx:143`, `GlassLayout.tsx:185`, and `AtlasLayout.tsx:169` with `getCommandShortcutLabel()`.
- [ ] **Step 4: Run tests + build**
  Run: `npm --prefix panel/frontend test -- --run && npm --prefix panel/frontend run build`
  Expected: PASS.
- [ ] **Step 5: Commit**
  ```bash
  git add panel/frontend/src/utils/desktop.ts panel/frontend/src/components/CommandPalette.tsx panel/frontend/src/components/CommandLayout.tsx panel/frontend/src/components/Sidebar.tsx panel/frontend/src/components/GlassLayout.tsx panel/frontend/src/components/AtlasLayout.tsx panel/frontend/src/pages/Sites.tsx panel/frontend/src/__tests__/CommandPalette.test.tsx
  git commit -m "feat(ux): add live sites/databases/actions search to CommandPalette and OS-aware shortcut badge"
  ```

---

### Task 4: `Apps.tsx` Modal Migration, `Updates.tsx` Error State & `MetricInfoTip` Coverage

**Files:**
- Modify: `panel/frontend/src/pages/Apps.tsx:1-30,2145-3855` (11 hand-rolled `fixed inset-0` modals → `Modal.tsx`)
- Modify: `panel/frontend/src/pages/Updates.tsx:65-120`
- Modify: `panel/frontend/src/pages/{WordPress,Databases,Security,Dns,Logs,Files,Backups,Deploy,Crons,Updates}.tsx` (add `MetricInfoTip`s)
- Test: `panel/frontend/src/__tests__/layoutConsistency.test.ts`

- [ ] **Step 1: List exact `fixed inset-0` modal lines in `Apps.tsx`**
  Run: `git grep -n "fixed inset-0" -- panel/frontend/src/pages/Apps.tsx`
- [ ] **Step 2: Write failing test**
  In `layoutConsistency.test.ts`, assert `Apps.tsx` has zero hand-rolled `fixed inset-0` backdrop divs and each of the 10 pages (`WordPress`, `Databases`, `Security`, `Dns`, `Logs`, `Files`, `Backups`, `Deploy`, `Crons`, `Updates`) imports/uses `MetricInfoTip`.
- [ ] **Step 3: Migrate modals, add `Updates.tsx` error banner & `MetricInfoTip`s**
  - `Apps.tsx`: Import `Modal` from `../components/Modal` and replace each of the 11 `fixed inset-0` modal overlays with `<Modal open={...} onClose={...} title={...} ...>` (preserving exact inner form markup, handlers, and close conditions).
  - `Updates.tsx`: Replace `.catch(() => {})` at line ~78 with `setError(e instanceof Error ? e.message : "Failed to load updates")` and render an inline error banner with a **Retry** button calling the fetch helper.
  - Add 1–2 concise, accurate `MetricInfoTip` popovers on the primary header/KPI metric of each of the 10 pages (`WordPress`, `Databases`, `Security`, `Dns`, `Logs`, `Files`, `Backups`, `Deploy`, `Crons`, `Updates`), describing only real underlying behavior.
- [ ] **Step 4: Run full Track D verification**
  Run: `npm --prefix panel/frontend test -- --run && npm --prefix panel/frontend run build`
  Expected: PASS (0 errors).
- [ ] **Step 5: Commit**
  ```bash
  git add panel/frontend/src/pages/ panel/frontend/src/__tests__/layoutConsistency.test.ts
  git commit -m "feat(ux): migrate Apps modals to Modal primitive, add Updates error retry and MetricInfoTips across 10 pages"
  ```
