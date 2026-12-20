import {
  closeAppWindow,
  createStarterCustomCssFile,
  effectivePlaytimeHours,
  ensureGameCover,
  exportSyncJson,
  fetchHeroBackdrop,
  getBackupSettings,
  getRunningGame,
  getSyncSettings,
  importSyncJson,
  isTauriRuntime,
  launchGameProcess,
  openGameDir,
  saveBackupSettings,
  sendDiscordBackup,
  stopGameProcess,
  subscribeGameEvents,
  loadOptionalCustomCss,
  minimizeAppWindow,
  openFolderTarget,
  pickCustomCover,
  resetCustomCover,
  saveDesktopLibraryToSqlite,
  saveLocalCustomCss,
  saveSyncSettings,
  setAppFullscreen,
  syncAll,
  syncAmd,
  syncEpic,
  syncSteam,
  toggleMaximizeAppWindow,
} from "./backend";
import {
  getCoverUrl,
  getFallbackCoverUrl,
  getHeroBackdropUrls,
  installCoverImageHandlers,
  isLandscapeCoverUrl,
} from "./covers";
import { INITIAL_GAMES } from "./data";
import { installGamepadController, type GamepadDirection } from "./gamepad";
import { icons } from "./icons";
import type {
  BackupSettings,
  CustomCssInfo,
  FilterKey,
  GameEntry,
  ModalState,
  PlatformCode,
  SortDir,
  SortKey,
  SyncReport,
  SyncSettings,
  ViewMode,
} from "./types";

const BROWSER_DEMO_STORAGE_KEY = "zetlauncher.browserDemo.v1";

type CatalogOrigin = "demo" | "sqlite" | "empty";
type ToastTone = "info" | "error";

interface ToastItem {
  id: number;
  text: string;
  tone: ToastTone;
  leaving?: boolean;
}

interface ContextMenuState {
  gameId: string;
  x: number;
  y: number;
}

interface AppState {
  games: GameEntry[];
  catalogOrigin: CatalogOrigin;
  activeFilter: FilterKey;
  searchQuery: string;
  viewMode: ViewMode;
  sortKey: SortKey;
  sortDir: SortDir;
  selectedGameId: string | null;
  runningGameId: string | null;
  isSyncing: boolean;
  coverProgress: { done: number; total: number } | null;
  syncError: string | null;
  amdSyncLabel: string;
  lastSyncReport: SyncReport | null;
  syncSettings: SyncSettings;
  backupSettings: BackupSettings;
  backupBusy: "none" | "export" | "import" | "discord" | "save";
  backupError: string | null;
  webhookRevealed: boolean;
  moreMenuOpen: boolean;
  contextMenu: ContextMenuState | null;
  consoleMode: boolean;
  controllerConnected: boolean;
  controllerName: string;
  sidebarDrawerOpen: boolean;
  inspectorDrawerOpen: boolean;
  draftExe: string;
  draftArgs: string;
  draftGameId: string | null;
  modal: ModalState;
  customCssInfo: CustomCssInfo;
  toasts: ToastItem[];
}

const CONSOLE_FILTERS: Array<{ key: FilterKey; label: string }> = [
  { key: "installed", label: "Installed" },
  { key: "favorites", label: "Favorites" },
  { key: "all", label: "All Games" },
  { key: "steam", label: "Steam" },
  { key: "epic", label: "Epic" },
  { key: "non-steam", label: "Non-Steam" },
];

const FILTER_GROUPS: Array<{
  heading: string;
  items: Array<{ key: FilterKey; label: string; dotColor?: string }>;
}> = [
  {
    heading: "LIBRARY",
    items: [
      { key: "all", label: "All Games" },
      { key: "favorites", label: "Favorites" },
      { key: "installed", label: "Installed" },
    ],
  },
  {
    heading: "PLATFORMS",
    items: [
      { key: "steam", label: "Steam", dotColor: "var(--tag-stm)" },
      { key: "epic", label: "Epic Games", dotColor: "var(--tag-epc)" },
      { key: "non-steam", label: "Non-Steam", dotColor: "var(--tag-ext)" },
    ],
  },
  {
    heading: "UTILS",
    items: [
      { key: "hidden", label: "Hidden" },
      { key: "duplicates", label: "Duplicates" },
      { key: "blacklist", label: "Blacklist" },
    ],
  },
];

const FILTER_TITLES: Record<FilterKey, string> = {
  all: "All Games",
  favorites: "Favorites",
  installed: "Installed",
  steam: "Steam",
  epic: "Epic Games",
  "non-steam": "Non-Steam",
  hidden: "Hidden",
  duplicates: "Duplicates",
  blacklist: "Blacklist",
};

function loadInitialBrowserFallback(): { games: GameEntry[]; origin: CatalogOrigin } {
  // Inside Tauri desktop shell, never seed demo data; bootstrap loads SQLite + real manifests.
  if (isTauriRuntime()) {
    return { games: [], origin: "sqlite" };
  }

  try {
    const raw = localStorage.getItem(BROWSER_DEMO_STORAGE_KEY);
    if (raw) {
      const parsed = JSON.parse(raw) as {
        games: GameEntry[];
        origin?: CatalogOrigin;
      };
      if (Array.isArray(parsed.games)) {
        return {
          games: parsed.games,
          origin: parsed.games.length === 0 ? "empty" : "demo",
        };
      }
    }
  } catch {
    // Ignore malformed localStorage cache in browser preview.
  }
  return { games: structuredClone(INITIAL_GAMES), origin: "demo" };
}

async function persistGames(games: GameEntry[], origin: CatalogOrigin): Promise<void> {
  if (isTauriRuntime()) {
    try {
      await saveDesktopLibraryToSqlite(games);
    } catch (err) {
      state.syncError = `SQLite save failed: ${String(err)}`;
      updateWorkspaceRegions();
    }
    return;
  }

  try {
    localStorage.setItem(BROWSER_DEMO_STORAGE_KEY, JSON.stringify({ games, origin }));
  } catch {
    // Quota errors should not crash browser preview.
  }
}

function formatClockNow(): string {
  const now = new Date();
  const hh = String(now.getHours()).padStart(2, "0");
  const mm = String(now.getMinutes()).padStart(2, "0");
  return `${hh}:${mm}`;
}

function normalizeTitle(title: string): string {
  const cleaned = title
    .toLowerCase()
    .replace(/[\u2122\u00ae\u00a9]/g, " ")
    .replace(/\(tm\)|\(r\)|\(c\)/g, " ")
    .replace(/[^a-z0-9]+/g, " ")
    .trim();
  if (!cleaned) return "";
  const tokens = cleaned.split(/\s+/);
  let start = 0;
  if (tokens.length > 2 && tokens[0] === "ea" && tokens[1] === "sports") {
    start = 2;
  } else if (tokens.length > 1 && tokens[0] === "easports") {
    start = 1;
  }
  return tokens.slice(start).join("");
}

function getDuplicateIds(games: GameEntry[]): Set<string> {
  const buckets = new Map<string, string[]>();
  for (const g of games) {
    if (g.blacklisted || g.hidden) continue;
    const key = normalizeTitle(g.title);
    if (!key) continue;
    const list = buckets.get(key) ?? [];
    list.push(g.id);
    buckets.set(key, list);
  }
  const dupes = new Set<string>();
  for (const ids of buckets.values()) {
    if (ids.length > 1) {
      for (const id of ids) dupes.add(id);
    }
  }
  return dupes;
}

function matchesFilter(game: GameEntry, filter: FilterKey, dupeIds: Set<string>): boolean {
  if (filter === "blacklist") return game.blacklisted;
  if (game.blacklisted) return false;

  if (filter === "hidden") return game.hidden;
  if (game.hidden) return false;

  switch (filter) {
    case "all":
      return true;
    case "favorites":
      return game.favorite;
    case "installed":
      return game.installed;
    case "steam":
      return game.platform === "STM" || Boolean(game.mergedPlatforms?.includes("STM"));
    case "epic":
      return game.platform === "EPC" || Boolean(game.mergedPlatforms?.includes("EPC"));
    case "non-steam":
      return game.platform === "EXT" || Boolean(game.mergedPlatforms?.includes("EXT"));
    case "duplicates":
      return dupeIds.has(game.id);
    default:
      return true;
  }
}

function computeFilterCounts(games: GameEntry[]): Record<FilterKey, number> {
  const dupeIds = getDuplicateIds(games);
  const counts: Record<FilterKey, number> = {
    all: 0,
    favorites: 0,
    installed: 0,
    steam: 0,
    epic: 0,
    "non-steam": 0,
    hidden: 0,
    duplicates: 0,
    blacklist: 0,
  };
  const keys = Object.keys(counts) as FilterKey[];
  for (const game of games) {
    for (const key of keys) {
      if (matchesFilter(game, key, dupeIds)) {
        counts[key] += 1;
      }
    }
  }
  return counts;
}

function sortGames(list: GameEntry[], sortKey: SortKey, sortDir: SortDir): GameEntry[] {
  const factor = sortDir === "asc" ? 1 : -1;
  return [...list].sort((a, b) => {
    let cmp = 0;
    switch (sortKey) {
      case "playtime":
        cmp = effectivePlaytimeHours(a) - effectivePlaytimeHours(b);
        break;
      case "title":
        cmp = a.title.localeCompare(b.title, undefined, { sensitivity: "base" });
        break;
      case "avgFps":
        cmp = (a.avgFps ?? -1) - (b.avgFps ?? -1);
        break;
      case "lastPlayed": {
        const ta = a.lastPlayedIso ? Date.parse(a.lastPlayedIso) : 0;
        const tb = b.lastPlayedIso ? Date.parse(b.lastPlayedIso) : 0;
        cmp = ta - tb;
        break;
      }
      case "platform":
        cmp = a.platform.localeCompare(b.platform);
        break;
    }
    if (cmp === 0) {
      return a.title.localeCompare(b.title, undefined, { sensitivity: "base" });
    }
    return cmp * factor;
  });
}

function formatPlaytime(hours: number): string {
  const mins = Math.round(Math.max(0, hours) * 60);
  return mins < 60 ? `${mins}m` : `${Math.round(mins / 60)}h`;
}

function formatCardStats(game: GameEntry): string {
  const hours = formatPlaytime(effectivePlaytimeHours(game));
  const fps = game.avgFps !== null ? `${Math.round(game.avgFps)} fps` : "N/A fps";
  return `${hours} · ${fps}`;
}

function formatLastPlayed(iso: string | null): string {
  if (!iso) return "Never";
  const parsed = new Date(iso);
  if (Number.isNaN(parsed.getTime())) return "Never";
  return parsed.toLocaleDateString("en-US", {
    month: "short",
    day: "numeric",
    year: "numeric",
  });
}

function platformName(code: PlatformCode): string {
  if (code === "STM") return "Steam";
  if (code === "EPC") return "Epic Games";
  return "Non-Steam";
}

function escapeHtml(raw: string): string {
  return raw
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;")
    .replace(/'/g, "&#39;");
}

function renderPlatformPill(code: PlatformCode): string {
  const cls =
    code === "STM" ? "platform-stm" : code === "EPC" ? "platform-epc" : "platform-ext";
  return `<span class="platform-pill ${cls}" title="${platformName(code)}">${code}</span>`;
}

const initialData = loadInitialBrowserFallback();

const state: AppState = {
  games: initialData.games,
  catalogOrigin: initialData.origin,
  activeFilter: "installed",
  searchQuery: "",
  viewMode: "grid",
  sortKey: "playtime",
  sortDir: "desc",
  selectedGameId: initialData.games[0]?.id ?? null,
  runningGameId: null,
  isSyncing: isTauriRuntime(),
  coverProgress: null,
  syncError: null,
  amdSyncLabel: isTauriRuntime() ? "not synced" : "synced 2m ago",
  lastSyncReport: null,
  syncSettings: {
    steamApiKey: "",
    steamId64: "",
    amdGmdbPath: "",
    steamgriddbApiKey: "",
  },
  backupSettings: {
    discordWebhookUrl: "",
    autoBackupDiscord: false,
    lastSyncStatus: "",
  },
  backupBusy: "none",
  backupError: null,
  webhookRevealed: false,
  moreMenuOpen: false,
  contextMenu: null,
  consoleMode: false,
  controllerConnected: false,
  controllerName: "",
  sidebarDrawerOpen: false,
  inspectorDrawerOpen: false,
  draftExe: initialData.games[0]?.executable ?? "",
  draftArgs: initialData.games[0]?.launchArgs ?? "",
  draftGameId: initialData.games[0]?.id ?? null,
  modal: { kind: "none" },
  customCssInfo: {
    configDir: "%APPDATA%\\com.zetlauncher.desktop",
    customCssPath: "%APPDATA%\\com.zetlauncher.desktop\\custom.css",
    exists: false,
    css: "",
  },
  toasts: [],
};

let toastCounter = 1;
let lastRenderedInspectorGameId: string | null = null;
let lastRenderedConsoleGameId: string | null = null;
let activeConsoleBgSlot: "a" | "b" = "a";
let currentConsoleBgUrl = "";
let currentConsoleRibbonSig = "";
let consoleLaunchPulseUntil = 0;

function pushToast(text: string, tone: ToastTone = "info"): void {
  const id = toastCounter++;
  state.toasts.push({ id, text, tone });
  if (state.toasts.length > 4) {
    state.toasts = state.toasts.slice(-4);
  }
  renderToastRegion();

  window.setTimeout(() => {
    const item = state.toasts.find((t) => t.id === id);
    if (item) {
      item.leaving = true;
      renderToastRegion();
    }
  }, 2330);

  window.setTimeout(() => {
    state.toasts = state.toasts.filter((t) => t.id !== id);
    renderToastRegion();
  }, 2500);
}

function getConsoleVisibleGames(): GameEntry[] {
  const dupeIds = getDuplicateIds(state.games);
  const filtered = state.games.filter((game) =>
    matchesFilter(game, state.activeFilter, dupeIds)
  );
  return sortGames(filtered, state.sortKey, state.sortDir);
}

function getVisibleGames(): GameEntry[] {
  if (state.consoleMode) {
    return getConsoleVisibleGames();
  }
  const dupeIds = getDuplicateIds(state.games);
  const q = state.searchQuery.trim().toLowerCase();
  const filtered = state.games.filter((game) => {
    if (!matchesFilter(game, state.activeFilter, dupeIds)) return false;
    if (!q) return true;
    return (
      game.title.toLowerCase().includes(q) ||
      game.sourceLabel.toLowerCase().includes(q) ||
      game.platform.toLowerCase().includes(q) ||
      game.executable.toLowerCase().includes(q)
    );
  });
  return sortGames(filtered, state.sortKey, state.sortDir);
}

function syncInspectorDraftWithSelection(): void {
  const selected = state.games.find((g) => g.id === state.selectedGameId) ?? null;
  if (!selected) {
    state.draftGameId = null;
    state.draftExe = "";
    state.draftArgs = "";
    return;
  }
  if (state.draftGameId !== selected.id) {
    state.draftGameId = selected.id;
    state.draftExe = selected.executable;
    state.draftArgs = selected.launchArgs;
  }
}

function ensureValidSelection(visibleGames: GameEntry[]): void {
  if (state.selectedGameId && visibleGames.some((g) => g.id === state.selectedGameId)) {
    syncInspectorDraftWithSelection();
    return;
  }
  state.selectedGameId = visibleGames[0]?.id ?? null;
  syncInspectorDraftWithSelection();
}

function selectGame(gameId: string, openDrawerOnCompact = false): void {
  state.selectedGameId = gameId;
  state.moreMenuOpen = false;
  syncInspectorDraftWithSelection();
  if (openDrawerOnCompact && window.innerWidth < 1120) {
    state.inspectorDrawerOpen = true;
  }
  updateWorkspaceRegions();
}

function buildShellMarkup(): string {
  return `
    <header class="topbar" data-tauri-drag-region>
      <div class="topbar-left" data-tauri-drag-region>
        <button type="button" class="btn btn-icon mobile-drawer-btn" id="btn-toggle-sidebar" aria-label="Toggle filters menu">
          ${icons.sidebar}
        </button>
        <div class="brand" data-tauri-drag-region>
          <span class="brand-mark">${icons.brandZ}</span>
          <span class="brand-wordmark" data-tauri-drag-region>ZetLauncher</span>
        </div>
      </div>

      <div class="topbar-center">
        <div class="search-box">
          <span class="search-icon">${icons.search}</span>
          <label for="global-search" class="sr-only">Search games</label>
          <input
            id="global-search"
            class="search-input"
            type="search"
            placeholder="Search games..."
            autocomplete="off"
            spellcheck="false"
          />
          <span class="search-kbd" id="search-kbd-hint">/</span>
          <button type="button" class="search-clear" id="btn-clear-search" aria-label="Clear search" hidden>
            ${icons.close}
          </button>
        </div>

        <button type="button" class="btn" id="btn-sync" aria-label="Sync game libraries and AMD telemetry">
          <span class="sync-icon-wrap" id="sync-icon-wrap">${icons.sync}</span>
          <span id="sync-btn-label">Sync</span>
        </button>

        <div class="view-toggle" role="group" aria-label="View mode">
          <button type="button" class="view-toggle-btn" id="btn-view-grid" aria-pressed="true">
            ${icons.grid}
            <span>Grid</span>
          </button>
          <button type="button" class="view-toggle-btn" id="btn-view-list" aria-pressed="false">
            ${icons.list}
            <span>List</span>
          </button>
        </div>
      </div>

      <div class="topbar-right">
        <button
          type="button"
          class="btn console-mode-trigger"
          id="btn-console-mode"
          aria-label="Enter fullscreen Console Mode (F11)"
          title="Console Mode (F11)"
        >
          ${icons.gamepad}
          <span>Console</span>
        </button>
        <button type="button" class="btn btn-icon mobile-drawer-btn mobile-inspector-btn" id="btn-toggle-inspector" aria-label="Toggle game inspector">
          ${icons.inspector}
        </button>
        <div class="window-controls" role="group" aria-label="Window controls">
          <button type="button" class="win-btn" id="win-minimize" aria-label="Minimize window" title="Minimize">
            ${icons.minimize}
          </button>
          <button type="button" class="win-btn" id="win-maximize" aria-label="Maximize or restore window" title="Maximize">
            ${icons.maximize}
          </button>
          <button type="button" class="win-btn win-btn-close" id="win-close" aria-label="Close window" title="Close">
            ${icons.close}
          </button>
        </div>
      </div>
    </header>

    <div class="workbench">
      <div class="drawer-scrim" id="drawer-scrim"></div>
      <aside class="sidebar" id="sidebar-panel" aria-label="Library filters"></aside>
      <main class="main-pane" id="main-pane" aria-label="Game library"></main>
      <aside class="inspector" id="inspector-panel" aria-label="Selected game inspector"></aside>
    </div>

    <footer class="status-strip" id="status-strip" role="status" aria-live="polite"></footer>
    <div
      class="console-overlay"
      id="console-overlay"
      role="dialog"
      aria-modal="true"
      aria-label="Console Mode"
      aria-hidden="true"
    >
      <div class="console-bg-stage">
        <img class="console-bg-layer" id="console-bg-a" alt="" />
        <img class="console-bg-layer" id="console-bg-b" alt="" />
        <div class="console-bg-vignette"></div>
      </div>
      <header class="console-topbar" id="console-topbar"></header>
      <section class="console-ribbon-section" id="console-ribbon-section">
        <div class="console-ribbon" id="console-ribbon" role="listbox" aria-label="Console game ribbon"></div>
      </section>
      <section class="console-hero" id="console-hero"></section>
      <footer class="console-footer" id="console-footer"></footer>
    </div>
    <div id="modal-root"></div>
    <div id="context-menu-root"></div>
    <div class="toast-region" id="toast-region" aria-live="polite"></div>
  `;
}

function renderSidebar(): void {
  const el = document.getElementById("sidebar-panel");
  if (!el) return;
  el.classList.toggle("is-open", state.sidebarDrawerOpen);

  const counts = computeFilterCounts(state.games);
  const groupsHtml = FILTER_GROUPS.map((group) => {
    const itemsHtml = group.items
      .map((item) => {
        const isCurrent = state.activeFilter === item.key;
        const dot = item.dotColor
          ? `<span class="filter-platform-dot" style="background-color:${item.dotColor}"></span>`
          : "";
        return `
          <button
            type="button"
            class="filter-btn"
            data-filter="${item.key}"
            ${isCurrent ? 'aria-current="page"' : ""}
          >
            <span class="filter-btn-label">${dot}<span>${escapeHtml(item.label)}</span></span>
            <span class="filter-count">${counts[item.key]}</span>
          </button>
        `;
      })
      .join("");

    return `
      <section class="filter-group" aria-label="${escapeHtml(group.heading)}">
        <h2 class="filter-group-heading">${escapeHtml(group.heading)}</h2>
        ${itemsHtml}
      </section>
    `;
  }).join("");

  el.innerHTML = `
    <div>
      <div class="sidebar-mobile-header">
        <span class="sidebar-mobile-title">Filters</span>
        <button type="button" class="btn btn-icon" id="btn-close-sidebar" aria-label="Close filters drawer">
          ${icons.close}
        </button>
      </div>
      <nav class="sidebar-groups" aria-label="Game categories">
        ${groupsHtml}
      </nav>
    </div>
    <div class="sidebar-footer">
      <button type="button" class="filter-btn" id="btn-open-add-game">
        <span class="filter-btn-label">${icons.plus}<span>Add Non-Steam</span></span>
      </button>
      <button type="button" class="filter-btn" id="btn-open-settings">
        <span class="filter-btn-label">${icons.settings}<span>Settings</span></span>
      </button>
    </div>
  `;
}

function renderMainPane(visibleGames: GameEntry[]): void {
  const el = document.getElementById("main-pane");
  if (!el) return;
  const prevScrollTop = document.getElementById("pane-scroll")?.scrollTop ?? 0;

  const title = FILTER_TITLES[state.activeFilter];
  const countLabel = `${visibleGames.length} ${visibleGames.length === 1 ? "title" : "titles"}`;
  const originBadge =
    state.catalogOrigin === "demo"
      ? `<span class="catalog-source-badge" title="Browser preview fallback catalog. Running inside Tauri loads real SQLite and local store manifests.">[DEMO] Browser Preview</span>`
      : state.catalogOrigin === "sqlite"
        ? `<span class="catalog-source-badge">SQLite · Local Stores</span>`
        : "";

  let stateBannerHtml = "";
  if (state.isSyncing) {
    stateBannerHtml = `
      <div class="state-banner" role="status">
        <span class="state-banner-text">Syncing Steam manifests, Epic Games metadata, and AMD frame telemetry...</span>
      </div>
    `;
  } else if (state.syncError) {
    stateBannerHtml = `
      <div class="state-banner state-banner-error" role="alert">
        <span class="state-banner-text">${escapeHtml(state.syncError)}</span>
        <div class="pane-controls">
          <button type="button" class="btn" id="btn-retry-sync">Retry Sync</button>
          <button type="button" class="btn" id="btn-dismiss-error">Dismiss</button>
        </div>
      </div>
    `;
  }

  let contentHtml = "";
  if (visibleGames.length === 0) {
    contentHtml = renderEmptyState();
  } else if (state.viewMode === "grid") {
    contentHtml = renderPosterGrid(visibleGames);
  } else {
    contentHtml = renderGamesTable(visibleGames);
  }

  const sortIcon = state.sortDir === "asc" ? icons.sortAsc : icons.sortDesc;
  const sortDirLabel =
    state.sortDir === "asc"
      ? "Sort ascending (switch to descending)"
      : "Sort descending (switch to ascending)";

  el.innerHTML = `
    <div class="pane-toolbar">
      <div class="pane-title-group">
        <h1 class="pane-heading">${escapeHtml(title)}</h1>
        <span class="pane-subcount">${countLabel}</span>
        ${originBadge}
      </div>
      <div class="pane-controls">
        <label for="sort-select" class="sort-label">Sort</label>
        <select id="sort-select" class="sort-select" aria-label="Sort games by">
          <option value="playtime" ${state.sortKey === "playtime" ? "selected" : ""}>Playtime</option>
          <option value="title" ${state.sortKey === "title" ? "selected" : ""}>Title</option>
          <option value="lastPlayed" ${state.sortKey === "lastPlayed" ? "selected" : ""}>Last Played</option>
          <option value="avgFps" ${state.sortKey === "avgFps" ? "selected" : ""}>Avg FPS</option>
          <option value="platform" ${state.sortKey === "platform" ? "selected" : ""}>Platform</option>
        </select>
        <button
          type="button"
          class="btn sort-dir-btn"
          id="btn-sort-dir"
          aria-label="${sortDirLabel}"
          title="${sortDirLabel}"
        >
          ${sortIcon}
        </button>
      </div>
    </div>
    ${stateBannerHtml}
    <div class="pane-scroll" id="pane-scroll">
      ${contentHtml}
    </div>
  `;
  if (prevScrollTop > 0) {
    const nextScroll = document.getElementById("pane-scroll");
    if (nextScroll) nextScroll.scrollTop = prevScrollTop;
  }
}

function renderEmptyState(): string {
  if (state.isSyncing && state.games.length === 0) {
    return `
      <div class="empty-state" role="status">
        <h3>Scanning local game manifests...</h3>
        <p>Reading SQLite library and installed Steam and Epic Games manifests on this machine.</p>
      </div>
    `;
  }

  if (state.searchQuery.trim().length > 0) {
    return `
      <div class="empty-state">
        <h3>No matches for "${escapeHtml(state.searchQuery.trim())}"</h3>
        <p>Check spelling or clear the search filter to browse ${escapeHtml(FILTER_TITLES[state.activeFilter])}.</p>
        <div class="empty-state-actions">
          <button type="button" class="btn btn-primary" data-empty-action="clear-search">Clear Search</button>
        </div>
      </div>
    `;
  }

  if (state.games.length === 0) {
    const demoResetBtn = !isTauriRuntime()
      ? `<button type="button" class="btn" data-empty-action="load-demo">Load [DEMO] Catalog</button>`
      : "";
    return `
      <div class="empty-state">
        <h3>No games in library yet</h3>
        <p>Run Sync to scan installed Steam and Epic manifests into SQLite, or register a standalone executable manually.</p>
        <div class="empty-state-actions">
          <button type="button" class="btn btn-primary" data-empty-action="sync">Sync Stores</button>
          <button type="button" class="btn" data-empty-action="add-game">Add Non-Steam Game</button>
          ${demoResetBtn}
        </div>
      </div>
    `;
  }

  const descriptions: Partial<Record<FilterKey, string>> = {
    duplicates: "No titles share a matching name across Steam, Epic Games, and Non-Steam sources.",
    blacklist: "Blacklisted launchers and redistributables stay excluded from All Games and store counts.",
    hidden: "Hidden games are tucked away from main views. Use the Hide button in the inspector to move a title here.",
    favorites: "Pin frequently played titles from the inspector More menu to keep them in Favorites.",
  };

  const detail =
    descriptions[state.activeFilter] ??
    `No titles currently match the ${FILTER_TITLES[state.activeFilter]} filter.`;

  return `
    <div class="empty-state">
      <h3>No titles in ${escapeHtml(FILTER_TITLES[state.activeFilter])}</h3>
      <p>${escapeHtml(detail)}</p>
      <div class="empty-state-actions">
        <button type="button" class="btn" data-empty-action="show-all">View All Games</button>
      </div>
    </div>
  `;
}

function renderPosterGrid(visibleGames: GameEntry[]): string {
  const cards = visibleGames
    .map((game) => {
      const selected = game.id === state.selectedGameId;
      const isRunning = game.id === state.runningGameId;
      const cover = getCoverUrl(game);
      const fallback = getFallbackCoverUrl(game);
      const landscape = isLandscapeCoverUrl(cover);

      let topChip = "";
      if (isRunning) {
        topChip = `<span class="poster-status-chip poster-status-running">Running</span>`;
      } else if (game.mergedPlatforms && game.mergedPlatforms.length > 1) {
        topChip = `<span class="poster-status-chip">${escapeHtml(game.mergedPlatforms.join("+"))}</span>`;
      } else if (!game.installed) {
        topChip = `<span class="poster-status-chip">Not installed</span>`;
      }

      const favPin = game.favorite
        ? `<span class="poster-status-chip" title="Pinned to Favorites">${icons.pin}</span>`
        : "<span></span>";

      const quickLabel = isRunning
        ? `Stop ${game.title}`
        : `Play ${game.title}`;

      return `
        <div
          class="poster-card"
          role="option"
          tabindex="0"
          data-game-id="${escapeHtml(game.id)}"
          aria-selected="${selected ? "true" : "false"}"
        >
          <div class="poster-art-wrap${landscape ? " is-landscape" : ""}">
            <img class="poster-art-bg" src="${cover}" data-fallback="${fallback}" alt="" aria-hidden="true" />
            <img class="poster-art" src="${cover}" data-fallback="${fallback}" alt="" loading="lazy" />
            <div class="poster-badges-top">
              ${topChip}
              ${favPin}
            </div>
            <button
              type="button"
              class="poster-quick-play${isRunning ? " is-running" : ""}"
              data-quick-play="${escapeHtml(game.id)}"
              aria-label="${escapeHtml(quickLabel)}"
              title="${isRunning ? "Stop" : "Play"}"
            >${isRunning ? icons.stop : icons.play}</button>
          </div>
          <div class="poster-caption">
            <div class="poster-title-row">
              <span class="poster-title">${escapeHtml(game.title)}</span>
            </div>
            <div class="poster-meta-row">
              ${renderPlatformPill(game.platform)}
              <span class="poster-stats">${escapeHtml(formatCardStats(game))}</span>
            </div>
          </div>
        </div>
      `;
    })
    .join("");

  return `<div class="poster-grid" role="listbox" aria-label="Games poster grid">${cards}</div>`;
}

function renderSortHeaderCell(label: string, key: SortKey, numeric = false): string {
  const isCurrent = state.sortKey === key;
  const ariaSort = !isCurrent ? "none" : state.sortDir === "asc" ? "ascending" : "descending";
  const indicator = isCurrent ? (state.sortDir === "asc" ? icons.sortAsc : icons.sortDesc) : "";
  return `
    <th scope="col" aria-sort="${ariaSort}">
      <button type="button" class="th-sort-btn ${numeric ? "num-col" : ""}" data-sort-col="${key}">
        <span>${escapeHtml(label)}</span>
        ${indicator}
      </button>
    </th>
  `;
}

function renderGamesTable(visibleGames: GameEntry[]): string {
  const rows = visibleGames
    .map((game) => {
      const selected = game.id === state.selectedGameId;
      const isRunning = game.id === state.runningGameId;
      const cover = getCoverUrl(game);
      const fpsText = game.avgFps !== null ? `${Math.round(game.avgFps)} fps` : "N/A";
      const statusText = isRunning ? "Running" : game.installed ? "Ready" : "Not installed";

      return `
        <tr
          tabindex="0"
          data-game-id="${escapeHtml(game.id)}"
          aria-selected="${selected ? "true" : "false"}"
        >
          <td>
            <div class="td-title-cell">
              <img class="td-mini-cover" src="${cover}" data-fallback="${getFallbackCoverUrl(game)}" alt="" loading="lazy" />
              <span class="td-title-text">${escapeHtml(game.title)}</span>
            </div>
          </td>
          <td>${renderPlatformPill(game.platform)}</td>
          <td class="td-num">${formatPlaytime(effectivePlaytimeHours(game))}</td>
          <td class="td-num">${fpsText}</td>
          <td class="td-num">${escapeHtml(formatLastPlayed(game.lastPlayedIso))}</td>
          <td class="td-num">${escapeHtml(statusText)}</td>
        </tr>
      `;
    })
    .join("");

  return `
    <div class="table-wrap">
      <table class="games-table" aria-label="Games list table">
        <thead>
          <tr>
            ${renderSortHeaderCell("Title", "title")}
            ${renderSortHeaderCell("Platform", "platform")}
            ${renderSortHeaderCell("Playtime", "playtime", true)}
            ${renderSortHeaderCell("Avg FPS", "avgFps", true)}
            ${renderSortHeaderCell("Last Played", "lastPlayed", true)}
            <th scope="col"><span class="th-sort-btn num-col">State</span></th>
          </tr>
        </thead>
        <tbody>
          ${rows}
        </tbody>
      </table>
    </div>
  `;
}

function renderInspector(): void {
  const el = document.getElementById("inspector-panel");
  if (!el) return;
  el.classList.toggle("is-open", state.inspectorDrawerOpen);

  const game = state.games.find((g) => g.id === state.selectedGameId) ?? null;
  if (!game) {
    lastRenderedInspectorGameId = null;
    el.innerHTML = `
      <div class="inspector-empty">
        Select a game from the library to view telemetry, launch arguments, and executable settings.
      </div>
    `;
    return;
  }

  const isSwitching =
    lastRenderedInspectorGameId !== null && lastRenderedInspectorGameId !== game.id;
  lastRenderedInspectorGameId = game.id;

  const cover = getCoverUrl(game);
  const isRunning = state.runningGameId === game.id;
  const isDirty = state.draftExe !== game.executable || state.draftArgs !== game.launchArgs;
  const playBtnLabel = isRunning ? "Stop" : game.installed ? "Play" : "Install / Launch";
  const playBtnIcon = isRunning ? icons.stop : icons.play;
  const hideLabel = game.hidden ? "Unhide game" : "Hide game";
  const hideIcon = game.hidden ? icons.unhide : icons.hide;
  const fpsVal = game.avgFps !== null ? `${Math.round(game.avgFps)} fps` : "N/A";
  const sourceShort =
    game.mergedPlatforms && game.mergedPlatforms.length > 1
      ? game.mergedPlatforms.map(platformName).join(" + ")
      : platformName(game.platform);

  const hasCustomCover = Boolean(game.customCoverUrl?.trim());
  const moreMenuHtml = state.moreMenuOpen
    ? `
      <div class="more-menu" role="menu" aria-label="Additional game actions">
        <button type="button" class="more-menu-item" role="menuitem" data-inspector-action="toggle-favorite">
          <span>${game.favorite ? "Remove from Favorites" : "Add to Favorites"}</span>
        </button>
        <button type="button" class="more-menu-item" role="menuitem" data-inspector-action="change-cover">
          <span>Change Cover...</span>
        </button>
        ${
          hasCustomCover
            ? `<button type="button" class="more-menu-item" role="menuitem" data-inspector-action="reset-cover">
                <span>Reset Custom Cover</span>
              </button>`
            : ""
        }
        <button type="button" class="more-menu-item" role="menuitem" data-inspector-action="toggle-installed">
          <span>${game.installed ? "Mark as Not Installed" : "Mark as Installed"}</span>
        </button>
        <button type="button" class="more-menu-item" role="menuitem" data-inspector-action="edit-metadata">
          <span>Edit Metadata...</span>
        </button>
      </div>
    `
    : "";

  const blacklistLabel = game.blacklisted ? "Restore from Blacklist" : "Add to Blacklist";

  el.innerHTML = `
    <div class="inspector-banner${isSwitching ? " is-switching" : ""}">
      <button type="button" class="btn btn-icon inspector-mobile-close" id="btn-close-inspector" aria-label="Close game inspector">
        ${icons.close}
      </button>
      <img class="inspector-banner-img" src="${cover}" data-fallback="${getFallbackCoverUrl(game)}" alt="" />
      <div class="inspector-banner-scrim"></div>
      <div class="inspector-banner-content">
        <div class="inspector-thumb-wrap">
          <img class="inspector-thumb" src="${cover}" data-fallback="${getFallbackCoverUrl(game)}" alt="${escapeHtml(game.title)} cover" />
        </div>
        <div class="inspector-headings">
          <h2 class="inspector-title">${escapeHtml(game.title)}</h2>
          <div class="inspector-subtitle">
            ${renderPlatformPill(game.platform)}
            <span>${escapeHtml(game.sourceLabel)}</span>
          </div>
        </div>
      </div>
    </div>

    <div class="inspector-body${isSwitching ? " is-switching" : ""}">
      <div class="inspector-actions-bar">
        <button type="button" class="btn btn-primary btn-play" id="btn-inspector-play">
          ${playBtnIcon}
          <span>${playBtnLabel}</span>
        </button>
        <button
          type="button"
          class="btn inspector-icon-btn"
          id="btn-inspector-folder"
          aria-label="Open install folder"
          title="Open install folder"
        >
          ${icons.folder}
        </button>
        <button
          type="button"
          class="btn inspector-icon-btn"
          id="btn-inspector-hide"
          aria-label="${hideLabel}"
          aria-pressed="${game.hidden ? "true" : "false"}"
          title="${hideLabel}"
        >
          ${hideIcon}
        </button>
        <button
          type="button"
          class="btn inspector-icon-btn"
          id="btn-inspector-more"
          aria-label="More actions"
          aria-expanded="${state.moreMenuOpen ? "true" : "false"}"
          title="More actions"
        >
          ${icons.more}
        </button>
        ${moreMenuHtml}
      </div>

      <div class="stats-grid" aria-label="Game telemetry">
        <div class="stat-card">
          <span class="stat-label">Playtime</span>
          <span class="stat-value">${effectivePlaytimeHours(game) * 60 < 60 ? formatPlaytime(effectivePlaytimeHours(game)) : `${effectivePlaytimeHours(game).toFixed(1)} h`}</span>
        </div>
        <div class="stat-card">
          <span class="stat-label">Avg FPS</span>
          <span class="stat-value">${fpsVal}</span>
        </div>
        <div class="stat-card">
          <span class="stat-label">Last Played</span>
          <span class="stat-value">${escapeHtml(formatLastPlayed(game.lastPlayedIso))}</span>
        </div>
        <div class="stat-card">
          <span class="stat-label">Source</span>
          <span class="stat-value" title="${escapeHtml(sourceShort)}">${escapeHtml(sourceShort)}</span>
        </div>
      </div>

      <form class="inspector-form" id="inspector-launch-form">
        <div class="field-group">
          <label class="field-label" for="input-executable">Executable</label>
          <input
            id="input-executable"
            class="field-input mono-path"
            type="text"
            value="${escapeHtml(state.draftExe)}"
            placeholder="C:\\Games\\Title\\game.exe"
            spellcheck="false"
          />
        </div>
        <div class="field-group">
          <label class="field-label" for="input-launch-args">Launch Args</label>
          <input
            id="input-launch-args"
            class="field-input mono-path"
            type="text"
            value="${escapeHtml(state.draftArgs)}"
            placeholder="-fullscreen -skipintro"
            spellcheck="false"
          />
        </div>
        <div class="form-footer">
          <span class="save-hint" id="launch-save-hint">${isDirty ? "Unsaved changes" : "Launch config saved"}</span>
          <button type="submit" class="btn ${isDirty ? "btn-primary" : ""}" id="btn-save-launch">Save</button>
        </div>
      </form>

      <div class="inspector-links">
        <button type="button" class="action-link" data-inspector-action="change-cover">Change Cover</button>
        ${
          hasCustomCover
            ? `<button type="button" class="action-link" data-inspector-action="reset-cover">Reset Cover</button>`
            : ""
        }
        <button type="button" class="action-link" data-inspector-action="open-merge">Merge</button>
        <button type="button" class="action-link" data-inspector-action="edit-metadata">Edit Metadata</button>
        <button type="button" class="action-link action-link-danger" data-inspector-action="toggle-blacklist">${blacklistLabel}</button>
      </div>
    </div>
  `;
}

function renderStatusStrip(): void {
  const el = document.getElementById("status-strip");
  if (!el) return;

  const activeGames = state.games.filter((g) => !g.blacklisted);
  const stmCount = activeGames.filter(
    (g) => g.platform === "STM" || g.mergedPlatforms?.includes("STM")
  ).length;
  const epcCount = activeGames.filter(
    (g) => g.platform === "EPC" || g.mergedPlatforms?.includes("EPC")
  ).length;

  const runningGame = state.runningGameId
    ? state.games.find((g) => g.id === state.runningGameId) ?? null
    : null;

  const runStateText = runningGame ? `Running · ${runningGame.title}` : "Idle";
  const dotClass = runningGame
    ? "status-indicator status-indicator-running"
    : "status-indicator";

  const isBrowserDemo = !isTauriRuntime() && state.catalogOrigin === "demo";
  const demoTagHtml = isBrowserDemo
    ? `<span class="status-demo-tag" title="Browser preview fallback catalog (outside Tauri)">[DEMO]</span>`
    : "";
  const centerPrefix = isBrowserDemo ? "[DEMO] · " : "";
  const steamStatus = state.lastSyncReport && !state.lastSyncReport.steamOk ? "Steam warn" : "Steam OK";
  const epicStatus = state.lastSyncReport && !state.lastSyncReport.epicOk ? "Epic warn" : "Epic OK";
  const amdClause = state.amdSyncLabel.startsWith("AMD ")
    ? state.amdSyncLabel
    : `AMD ${state.amdSyncLabel}`;
  const warningsTitle =
    state.lastSyncReport && state.lastSyncReport.warnings.length > 0
      ? ` title="${escapeHtml(state.lastSyncReport.warnings.join(" | "))}"`
      : "";

  el.innerHTML = `
    <div class="status-left">
      ${demoTagHtml}
      <span class="${dotClass}"></span>
      <span>${escapeHtml(runStateText)}</span>
    </div>
    <div class="status-center"${warningsTitle}>
      ${centerPrefix}${steamStatus} (${stmCount}) · ${epicStatus} (${epcCount}) · ${escapeHtml(amdClause)}
    </div>
    <div class="status-right">v1.0.0</div>
  `;
}

function renderModal(): void {
  const root = document.getElementById("modal-root");
  if (!root) return;

  if (state.modal.kind === "none") {
    root.innerHTML = "";
    return;
  }

  if (state.modal.kind === "settings") {
    const inTauri = isTauriRuntime();
    const runtimeLabel = inTauri
      ? "Tauri Desktop Shell (SQLite + Local Manifests)"
      : "Browser Preview ([DEMO] Fallback)";
    const demoBtnHtml = !inTauri
      ? `<button type="button" class="btn" id="btn-reset-demo">Restore [DEMO] Catalog</button>`
      : "";

    root.innerHTML = `
      <div class="modal-backdrop" id="modal-backdrop">
        <div class="modal-card" role="dialog" aria-modal="true" aria-labelledby="modal-heading">
          <div class="modal-header">
            <h2 class="modal-title" id="modal-heading">Settings</h2>
            <button type="button" class="btn btn-icon" data-modal-close aria-label="Close settings">${icons.close}</button>
          </div>
          <div class="modal-body">
            <div>
              <strong>Runtime:</strong> <span class="mono-num">${runtimeLabel}</span>
            </div>
            <div class="field-group">
              <label class="field-label" for="settings-css-path">Optional User Stylesheet (loaded after src/styles.css)</label>
              <input
                id="settings-css-path"
                class="field-input mono-path"
                type="text"
                readonly
                value="${escapeHtml(state.customCssInfo.customCssPath)}"
              />
            </div>
            <div class="field-group">
              <label class="field-label" for="settings-custom-css">Live custom.css Override</label>
              <textarea
                id="settings-custom-css"
                class="modal-textarea"
                placeholder=":root { /* Override CSS tokens here */ }"
                spellcheck="false"
              >${escapeHtml(state.customCssInfo.css)}</textarea>
            </div>
            <div class="pane-controls" style="flex-wrap:wrap">
              <button type="button" class="btn" id="btn-reload-custom-css">Reload custom.css</button>
              <button type="button" class="btn" id="btn-starter-custom-css">Create Starter File</button>
              <button type="button" class="btn btn-primary" id="btn-apply-custom-css">Apply CSS Override</button>
            </div>
            <hr style="border:none;border-top:var(--border-subtle);width:100%;margin:4px 0" />
            <div class="field-group">
              <span class="field-label">Scanner Sync Sources (Read-Only)</span>
              <div class="pane-controls" style="flex-wrap:wrap">
                <button type="button" class="btn" data-sync-scope="all">Sync All</button>
                <button type="button" class="btn" data-sync-scope="steam">Sync Steam</button>
                <button type="button" class="btn" data-sync-scope="epic">Sync Epic</button>
                <button type="button" class="btn" data-sync-scope="amd">Sync AMD</button>
              </div>
            </div>
            <div class="stats-grid">
              <div class="field-group">
                <label class="field-label" for="settings-steam-id64">SteamID64 (optional Web API)</label>
                <input
                  id="settings-steam-id64"
                  class="field-input mono-path"
                  type="text"
                  placeholder="76561198000000000"
                  value="${escapeHtml(state.syncSettings.steamId64)}"
                />
              </div>
              <div class="field-group">
                <label class="field-label" for="settings-steam-key">Steam Web API Key (optional)</label>
                <input
                  id="settings-steam-key"
                  class="field-input mono-path"
                  type="password"
                  placeholder="Optional key"
                  value="${escapeHtml(state.syncSettings.steamApiKey)}"
                />
              </div>
            </div>
            <div class="field-group">
              <label class="field-label" for="settings-amd-path">AMD gmdb.blb Path Override (optional)</label>
              <input
                id="settings-amd-path"
                class="field-input mono-path"
                type="text"
                placeholder="%LOCALAPPDATA%\\AMD\\CN\\gmdb.blb"
                value="${escapeHtml(state.syncSettings.amdGmdbPath)}"
              />
            </div>
            <div class="field-group">
              <label class="field-label" for="settings-steamgriddb-key">SteamGridDB API Key (optional, local-only · 600×900 Non-Steam covers)</label>
              <input
                id="settings-steamgriddb-key"
                class="field-input mono-path"
                type="password"
                placeholder="Optional key from steamgriddb.com/profile/preferences/api"
                autocomplete="off"
                value="${escapeHtml(state.syncSettings.steamgriddbApiKey ?? "")}"
              />
            </div>
            <div class="pane-controls">
              <button type="button" class="btn" id="btn-save-sync-settings">Save Scanner Settings</button>
            </div>
            <hr style="border:none;border-top:var(--border-subtle);width:100%;margin:4px 0" />
            <div class="field-group">
              <span class="settings-section-title">Backup &amp; Sync</span>
              <p class="settings-helper">
                Portable metadata backup (<code>zetlauncher-sync.json</code>). Excludes executable paths, cover caches, API keys, and webhook URLs.
              </p>
              <div class="pane-controls" style="flex-wrap:wrap;margin-top:2px">
                <button
                  type="button"
                  class="btn"
                  id="btn-export-sync-json"
                  ${state.backupBusy !== "none" ? "disabled" : ""}
                >${state.backupBusy === "export" ? "Exporting..." : "Export Sync JSON"}</button>
                <button
                  type="button"
                  class="btn"
                  id="btn-import-sync-json"
                  ${state.backupBusy !== "none" ? "disabled" : ""}
                >${state.backupBusy === "import" ? "Importing..." : "Import Sync JSON"}</button>
              </div>
            </div>
            <div class="field-group">
              <label class="field-label" for="settings-discord-webhook">Discord Webhook Backup (Optional)</label>
              <p class="settings-helper">
                Optional: uploads only sanitized <code>zetlauncher-sync.json</code> to your own Discord channel webhook. Never runs unless enabled or clicked below.
              </p>
              <div class="input-reveal-row">
                <input
                  id="settings-discord-webhook"
                  class="field-input mono-path"
                  type="${state.webhookRevealed ? "text" : "password"}"
                  placeholder="https://discord.com/api/webhooks/..."
                  autocomplete="off"
                  spellcheck="false"
                  value="${escapeHtml(state.backupSettings.discordWebhookUrl)}"
                />
                <button
                  type="button"
                  class="btn"
                  id="btn-toggle-webhook-vis"
                  aria-pressed="${state.webhookRevealed ? "true" : "false"}"
                >${state.webhookRevealed ? "Hide" : "Show"}</button>
              </div>
            </div>
            <label class="toggle-row" for="settings-auto-backup-discord">
              <span class="toggle-row-text">Auto-backup to Discord on exit</span>
              <input
                id="settings-auto-backup-discord"
                class="toggle-checkbox"
                type="checkbox"
                ${state.backupSettings.autoBackupDiscord ? "checked" : ""}
              />
            </label>
            <div class="pane-controls" style="flex-wrap:wrap">
              <button
                type="button"
                class="btn"
                id="btn-save-backup-settings"
                ${state.backupBusy !== "none" ? "disabled" : ""}
              >${state.backupBusy === "save" ? "Saving..." : "Save Discord Settings"}</button>
              <button
                type="button"
                class="btn btn-primary"
                id="btn-send-discord-backup"
                ${state.backupBusy !== "none" ? "disabled" : ""}
              >${state.backupBusy === "discord" ? "Sending..." : "Send Backup Now"}</button>
            </div>
            <div
              class="backup-status-line${state.backupError ? " backup-status-error" : ""}"
              id="backup-status-line"
              role="status"
            >${escapeHtml(
              state.backupError ??
                (state.backupSettings.lastSyncStatus || "Status: No metadata backup exported or imported yet.")
            )}</div>
            <hr style="border:none;border-top:var(--border-subtle);width:100%;margin:4px 0" />
            <div class="field-group">
              <span class="field-label">Library Data & Diagnostics</span>
              <div class="pane-controls" style="flex-wrap:wrap">
                ${demoBtnHtml}
                <button type="button" class="btn" id="btn-clear-library">Clear Library (Empty State)</button>
                <button type="button" class="btn" id="btn-test-sync-error">Simulate Sync Error</button>
              </div>
            </div>
          </div>
          <div class="modal-footer">
            <button type="button" class="btn btn-primary" data-modal-close>Done</button>
          </div>
        </div>
      </div>
    `;
    return;
  }

  if (state.modal.kind === "edit-metadata") {
    const targetId = state.modal.gameId;
    const game = state.games.find((g) => g.id === targetId);
    if (!game) {
      state.modal = { kind: "none" };
      root.innerHTML = "";
      return;
    }
    root.innerHTML = `
      <div class="modal-backdrop" id="modal-backdrop">
        <form class="modal-card" id="form-edit-metadata" role="dialog" aria-modal="true" aria-labelledby="modal-heading">
          <div class="modal-header">
            <h2 class="modal-title" id="modal-heading">Edit Metadata</h2>
            <button type="button" class="btn btn-icon" data-modal-close aria-label="Close dialog">${icons.close}</button>
          </div>
          <div class="modal-body">
            <div class="field-group">
              <label class="field-label" for="meta-title">Title</label>
              <input id="meta-title" class="field-input" type="text" required value="${escapeHtml(game.title)}" />
            </div>
            <div class="stats-grid">
              <div class="field-group">
                <label class="field-label" for="meta-platform">Platform Tag</label>
                <select id="meta-platform" class="sort-select" style="width:100%;height:34px">
                  <option value="STM" ${game.platform === "STM" ? "selected" : ""}>STM (Steam)</option>
                  <option value="EPC" ${game.platform === "EPC" ? "selected" : ""}>EPC (Epic Games)</option>
                  <option value="EXT" ${game.platform === "EXT" ? "selected" : ""}>EXT (Non-Steam)</option>
                </select>
              </div>
              <div class="field-group">
                <label class="field-label" for="meta-source">Source Subtitle</label>
                <input id="meta-source" class="field-input" type="text" value="${escapeHtml(game.sourceLabel)}" />
              </div>
            </div>
            <div class="stats-grid">
              <div class="field-group">
                <label class="field-label" for="meta-hours">Playtime (hours)</label>
                <input id="meta-hours" class="field-input mono-path" type="number" min="0" step="0.5" value="${game.playtimeHours}" />
              </div>
              <div class="field-group">
                <label class="field-label" for="meta-fps">Avg FPS (blank if N/A)</label>
                <input id="meta-fps" class="field-input mono-path" type="number" min="1" max="999" value="${game.avgFps ?? ""}" />
              </div>
            </div>
            <div class="field-group">
              <label class="field-label" for="meta-dir">Install Directory</label>
              <input id="meta-dir" class="field-input mono-path" type="text" value="${escapeHtml(game.installDir)}" />
            </div>
            <div class="field-group">
              <label class="field-label" for="meta-cover">Custom Cover (local file or https:// URL)</label>
              <div class="input-reveal-row">
                <input id="meta-cover" class="field-input mono-path" type="text" placeholder="Choose a local image or paste https://..." value="${escapeHtml(game.customCoverUrl ?? "")}" />
                <button type="button" class="btn" id="btn-pick-cover-modal">Change Cover</button>
                ${
                  game.customCoverUrl
                    ? `<button type="button" class="btn" id="btn-reset-cover-modal">Reset</button>`
                    : ""
                }
              </div>
            </div>
          </div>
          <div class="modal-footer">
            <button type="button" class="btn" data-modal-close>Cancel</button>
            <button type="submit" class="btn btn-primary">Save Metadata</button>
          </div>
        </form>
      </div>
    `;
    return;
  }

  if (state.modal.kind === "merge") {
    const targetId = state.modal.gameId;
    const primary = state.games.find((g) => g.id === targetId);
    if (!primary) {
      state.modal = { kind: "none" };
      root.innerHTML = "";
      return;
    }
    const candidates = state.games.filter((g) => g.id !== primary.id && !g.blacklisted);
    const normPrimary = normalizeTitle(primary.title);
    candidates.sort((a, b) => {
      const aMatch = normalizeTitle(a.title) === normPrimary ? 0 : 1;
      const bMatch = normalizeTitle(b.title) === normPrimary ? 0 : 1;
      return aMatch - bMatch || a.title.localeCompare(b.title);
    });

    const optionsHtml = candidates
      .map(
        (c) =>
          `<option value="${escapeHtml(c.id)}">${escapeHtml(c.title)} [${c.platform}] (${formatPlaytime(c.playtimeHours)})</option>`
      )
      .join("");

    root.innerHTML = `
      <div class="modal-backdrop" id="modal-backdrop">
        <form class="modal-card" id="form-merge-game" role="dialog" aria-modal="true" aria-labelledby="modal-heading">
          <div class="modal-header">
            <h2 class="modal-title" id="modal-heading">Merge Duplicate Entry</h2>
            <button type="button" class="btn btn-icon" data-modal-close aria-label="Close dialog">${icons.close}</button>
          </div>
          <div class="modal-body">
            <p style="margin:0">
              Combine another library entry into <strong>${escapeHtml(primary.title)}</strong> (${primary.platform}).
              Playtime hours will sum together and both store platforms will link to this record.
            </p>
            ${
              candidates.length > 0
                ? `<div class="field-group">
                    <label class="field-label" for="merge-target-select">Secondary Entry to Merge</label>
                    <select id="merge-target-select" class="sort-select" style="width:100%;height:36px">
                      ${optionsHtml}
                    </select>
                  </div>`
                : `<p style="margin:0">No other active entries are available to merge.</p>`
            }
          </div>
          <div class="modal-footer">
            <button type="button" class="btn" data-modal-close>Cancel</button>
            ${candidates.length > 0 ? `<button type="submit" class="btn btn-primary">Merge Entries</button>` : ""}
          </div>
        </form>
      </div>
    `;
    return;
  }

  if (state.modal.kind === "add-game") {
    root.innerHTML = `
      <div class="modal-backdrop" id="modal-backdrop">
        <form class="modal-card" id="form-add-game" role="dialog" aria-modal="true" aria-labelledby="modal-heading">
          <div class="modal-header">
            <h2 class="modal-title" id="modal-heading">Add Non-Steam Game</h2>
            <button type="button" class="btn btn-icon" data-modal-close aria-label="Close dialog">${icons.close}</button>
          </div>
          <div class="modal-body">
            <div class="field-group">
              <label class="field-label" for="add-title">Game Title</label>
              <input id="add-title" class="field-input" type="text" required placeholder="Hollow Knight" />
            </div>
            <div class="field-group">
              <label class="field-label" for="add-exe">Executable Path</label>
              <input id="add-exe" class="field-input mono-path" type="text" required placeholder="D:\\Games\\Title\\game.exe" />
            </div>
            <div class="field-group">
              <label class="field-label" for="add-args">Launch Arguments (optional)</label>
              <input id="add-args" class="field-input mono-path" type="text" placeholder="-fullscreen" />
            </div>
          </div>
          <div class="modal-footer">
            <button type="button" class="btn" data-modal-close>Cancel</button>
            <button type="submit" class="btn btn-primary">Add to Library</button>
          </div>
        </form>
      </div>
    `;
  }
}

function syncOpenSettingsDraftToState(): void {
  if (state.modal.kind !== "settings") return;
  const sid = document.getElementById("settings-steam-id64") as HTMLInputElement | null;
  const skey = document.getElementById("settings-steam-key") as HTMLInputElement | null;
  const amd = document.getElementById("settings-amd-path") as HTMLInputElement | null;
  const sgdb = document.getElementById("settings-steamgriddb-key") as HTMLInputElement | null;
  const css = document.getElementById("settings-custom-css") as HTMLTextAreaElement | null;
  const wh = document.getElementById("settings-discord-webhook") as HTMLInputElement | null;
  const auto = document.getElementById("settings-auto-backup-discord") as HTMLInputElement | null;

  if (sid) state.syncSettings.steamId64 = sid.value;
  if (skey) state.syncSettings.steamApiKey = skey.value;
  if (amd) state.syncSettings.amdGmdbPath = amd.value;
  if (sgdb) state.syncSettings.steamgriddbApiKey = sgdb.value;
  if (css) state.customCssInfo.css = css.value;
  if (wh) state.backupSettings.discordWebhookUrl = wh.value;
  if (auto) state.backupSettings.autoBackupDiscord = auto.checked;
}

const CONSOLE_HERO_ROTATE_MS = 9000;
const steamHeroUrlCache = new Map<string, string | null>();
const heroPathsById = new Map<string, string[]>();
const lastShownHeroIndexById = new Map<string, number>();
const heroAttemptedIds = new Set<string>();
const heroFetchInFlight = new Map<string, Promise<string[]>>();
let activeConsoleFocusedGameId: string | null = null;
let consoleHeroRotationTimer: number | null = null;
let consoleHeroTimerGameId: string | null = null;

function clearConsoleHeroRotationTimer(): void {
  if (consoleHeroRotationTimer !== null) {
    window.clearInterval(consoleHeroRotationTimer);
    consoleHeroRotationTimer = null;
  }
  consoleHeroTimerGameId = null;
}

function syncCachedHeroPathsOnGame(game: GameEntry): void {
  if (game.heroPaths && game.heroPaths.length > 0) {
    const clean = game.heroPaths.map((p) => p.trim()).filter(Boolean);
    if (clean.length > 0) {
      game.heroPaths = clean;
      game.heroPath = clean[0];
      heroPathsById.set(game.id, [...clean]);
      return;
    }
  }
  const known = heroPathsById.get(game.id);
  if (known && known.length > 0) {
    game.heroPaths = [...known];
    game.heroPath = known[0];
    return;
  }
  if (game.heroPath?.trim()) {
    const single = [game.heroPath.trim()];
    game.heroPaths = single;
    heroPathsById.set(game.id, single);
  }
}

function extractSteamAppId(game: GameEntry): string | null {
  if (game.id.startsWith("stm-")) {
    const sub = game.id.slice(4).trim();
    if (/^\d{1,12}$/.test(sub)) return sub;
  }
  const m = game.executable.match(/^steam:\/\/rungameid\/(\d{1,12})$/i);
  return m ? m[1] : null;
}

function canFetchHeroBackdrop(game: GameEntry): boolean {
  if (game.blacklisted) return false;
  return (
    Boolean(extractSteamAppId(game)) ||
    Boolean(state.syncSettings.steamgriddbApiKey?.trim())
  );
}

function applyConsoleBackdropUrl(
  targetUrl: string,
  fallbackUrl?: string,
  preferHeroFraming = false
): void {
  if (!targetUrl || targetUrl === currentConsoleBgUrl) return;
  const layerA = document.getElementById("console-bg-a") as HTMLImageElement | null;
  const layerB = document.getElementById("console-bg-b") as HTMLImageElement | null;
  if (!layerA || !layerB) return;

  currentConsoleBgUrl = targetUrl;
  const nextSlot: "a" | "b" = activeConsoleBgSlot === "a" ? "b" : "a";
  activeConsoleBgSlot = nextSlot;

  const incoming = nextSlot === "a" ? layerA : layerB;
  const outgoing = nextSlot === "a" ? layerB : layerA;
  const isSvg = targetUrl.startsWith("data:image/svg");

  const activate = (): void => {
    const nw = incoming.naturalWidth;
    const nh = incoming.naturalHeight;
    const isHero = preferHeroFraming || (!isSvg && nw > nh && nw >= 460);
    const isLowRes = !isSvg && !isHero && nw > 0 && nw < 420;
    const isPortrait = !isSvg && !isHero && !isLowRes && nh >= nw && nw < 1000;

    incoming.classList.toggle("is-hero-bg", isHero);
    incoming.classList.toggle("is-svg-bg", isSvg);
    incoming.classList.toggle("is-lowres-bg", isLowRes);
    incoming.classList.toggle("is-portrait-bg", isPortrait);
    // Restart CSS keyframe animation cleanly when this slot becomes active again
    incoming.classList.remove("is-active");
    void incoming.offsetWidth;
    incoming.classList.add("is-active");
    outgoing.classList.remove("is-active");
  };

  incoming.onload = activate;
  incoming.onerror = () => {
    if (fallbackUrl && fallbackUrl !== targetUrl) {
      currentConsoleBgUrl = "";
      applyConsoleBackdropUrl(fallbackUrl, undefined, false);
      return;
    }
    activate();
  };
  incoming.src = targetUrl;
  if (incoming.complete && incoming.naturalWidth > 0) {
    activate();
  }
}

function scheduleConsoleHeroRotation(game: GameEntry): void {
  if (!state.consoleMode || document.hidden || !document.hasFocus()) {
    clearConsoleHeroRotationTimer();
    return;
  }
  syncCachedHeroPathsOnGame(game);
  const urls = getHeroBackdropUrls(game);
  if (urls.length < 2) {
    clearConsoleHeroRotationTimer();
    return;
  }
  if (consoleHeroRotationTimer !== null && consoleHeroTimerGameId === game.id) {
    return;
  }

  clearConsoleHeroRotationTimer();
  consoleHeroTimerGameId = game.id;
  consoleHeroRotationTimer = window.setInterval(() => {
    if (
      !state.consoleMode ||
      document.hidden ||
      !document.hasFocus() ||
      state.selectedGameId !== game.id
    ) {
      clearConsoleHeroRotationTimer();
      return;
    }
    const liveGame = state.games.find((g) => g.id === game.id) ?? game;
    syncCachedHeroPathsOnGame(liveGame);
    const liveUrls = getHeroBackdropUrls(liveGame);
    if (liveUrls.length < 2) {
      clearConsoleHeroRotationTimer();
      return;
    }
    const prev = lastShownHeroIndexById.get(game.id) ?? 0;
    const nextIdx = (prev + 1) % liveUrls.length;
    lastShownHeroIndexById.set(game.id, nextIdx);
    applyConsoleBackdropUrl(liveUrls[nextIdx], getCoverUrl(liveGame), true);
  }, CONSOLE_HERO_ROTATE_MS);
}

function requestHeroBackdropOnce(game: GameEntry): Promise<string[]> {
  if (!isTauriRuntime()) return Promise.resolve([]);
  syncCachedHeroPathsOnGame(game);
  if (game.heroPaths && game.heroPaths.length > 0) {
    return Promise.resolve(game.heroPaths);
  }
  const inflight = heroFetchInFlight.get(game.id);
  if (inflight) return inflight;
  if (heroAttemptedIds.has(game.id) || !canFetchHeroBackdrop(game)) {
    return Promise.resolve([]);
  }

  heroAttemptedIds.add(game.id);
  const job = fetchHeroBackdrop(game.id)
    .then((paths) => {
      if (paths.length > 0) {
        heroPathsById.set(game.id, [...paths]);
        const live = state.games.find((g) => g.id === game.id);
        if (live) {
          live.heroPaths = [...paths];
          live.heroPath = paths[0];
        }
        game.heroPaths = [...paths];
        game.heroPath = paths[0];

        if (state.consoleMode && state.selectedGameId === game.id) {
          const targetGame = live ?? game;
          const urls = getHeroBackdropUrls(targetGame);
          if (urls.length > 0) {
            const prev = lastShownHeroIndexById.get(game.id);
            const idx =
              prev !== undefined && urls.length >= 2 ? (prev + 1) % urls.length : 0;
            lastShownHeroIndexById.set(game.id, idx);
            applyConsoleBackdropUrl(urls[idx], getCoverUrl(targetGame), true);
            scheduleConsoleHeroRotation(targetGame);
          }
        }
      }
      return paths;
    })
    .finally(() => {
      heroFetchInFlight.delete(game.id);
    });

  heroFetchInFlight.set(game.id, job);
  return job;
}

function updateConsoleBackdrop(game: GameEntry, fallbackCoverUrl: string): void {
  syncCachedHeroPathsOnGame(game);
  const isNewFocusOrReentry = activeConsoleFocusedGameId !== game.id;
  if (isNewFocusOrReentry) {
    activeConsoleFocusedGameId = game.id;
    clearConsoleHeroRotationTimer();
  }

  const heroUrls = getHeroBackdropUrls(game);
  if (heroUrls.length > 0) {
    let idx = lastShownHeroIndexById.get(game.id);
    if (idx === undefined) {
      idx = 0;
    } else if (isNewFocusOrReentry && heroUrls.length >= 2) {
      // Advance to the next hero on focus / Console Mode re-entry so revisiting feels fresh
      idx = (idx + 1) % heroUrls.length;
    } else {
      idx = idx % heroUrls.length;
    }
    lastShownHeroIndexById.set(game.id, idx);
    applyConsoleBackdropUrl(heroUrls[idx], fallbackCoverUrl, true);
    scheduleConsoleHeroRotation(game);
    return;
  }

  clearConsoleHeroRotationTimer();

  if (isTauriRuntime()) {
    // Render cached cover immediately, then lazily fetch widescreen heroes once and crossfade when ready.
    applyConsoleBackdropUrl(fallbackCoverUrl, undefined, false);
    void requestHeroBackdropOnce(game);
    return;
  }

  if (game.customCoverUrl?.trim()) {
    applyConsoleBackdropUrl(fallbackCoverUrl, undefined, false);
    return;
  }

  const appId = extractSteamAppId(game);
  if (appId) {
    if (steamHeroUrlCache.has(appId)) {
      const cachedHero = steamHeroUrlCache.get(appId);
      applyConsoleBackdropUrl(cachedHero ?? fallbackCoverUrl, fallbackCoverUrl, Boolean(cachedHero));
      return;
    }

    applyConsoleBackdropUrl(fallbackCoverUrl, undefined, false);
    const heroCandidate = `https://shared.akamai.steamstatic.com/store_item_assets/steam/apps/${appId}/library_hero.jpg`;
    const probe = new Image();
    probe.onload = () => {
      if (probe.naturalWidth >= 800 && probe.naturalWidth > probe.naturalHeight) {
        steamHeroUrlCache.set(appId, heroCandidate);
        if (state.consoleMode && state.selectedGameId === game.id) {
          applyConsoleBackdropUrl(heroCandidate, fallbackCoverUrl, true);
        }
      } else {
        steamHeroUrlCache.set(appId, null);
      }
    };
    probe.onerror = () => {
      steamHeroUrlCache.set(appId, null);
    };
    probe.src = heroCandidate;
    return;
  }

  applyConsoleBackdropUrl(fallbackCoverUrl, undefined, false);
}

function renderConsoleOverlay(visibleGames: GameEntry[]): void {
  const overlay = document.getElementById("console-overlay");
  if (!overlay) return;
  overlay.classList.toggle("is-open", state.consoleMode);
  overlay.setAttribute("aria-hidden", state.consoleMode ? "false" : "true");

  const triggerBtn = document.getElementById("btn-console-mode");
  if (triggerBtn) {
    triggerBtn.classList.toggle("has-pad", state.controllerConnected);
  }

  if (!state.consoleMode) {
    clearConsoleHeroRotationTimer();
    activeConsoleFocusedGameId = null;
    return;
  }

  const topbar = document.getElementById("console-topbar");
  const ribbonSection = document.getElementById("console-ribbon-section");
  const ribbon = document.getElementById("console-ribbon");
  const hero = document.getElementById("console-hero");
  const footer = document.getElementById("console-footer");
  if (!topbar || !ribbonSection || !ribbon || !hero || !footer) return;

  const pillsHtml = CONSOLE_FILTERS.map((item) => {
    const active = state.activeFilter === item.key;
    return `
      <button
        type="button"
        class="console-cat-btn"
        data-console-filter="${item.key}"
        aria-pressed="${active ? "true" : "false"}"
      >${escapeHtml(item.label)}</button>
    `;
  }).join("");

  const padHtml = state.controllerConnected
    ? `
      <div class="console-pad-indicator" title="${escapeHtml(state.controllerName || "Controller Connected")}">
        <span class="console-pad-dot"></span>
        ${icons.gamepad}
        <span>Controller Connected</span>
      </div>
    `
    : "";

  topbar.innerHTML = `
    <div class="console-nav-left">
      <span class="console-brand-pill" aria-hidden="true">${icons.brandZ}</span>
      <span class="console-shoulder-hint" aria-hidden="true">L1</span>
      <nav class="console-cat-pills" aria-label="Console categories">${pillsHtml}</nav>
      <span class="console-shoulder-hint" aria-hidden="true">R1</span>
    </div>
    <div class="console-nav-right">
      ${padHtml}
      <span class="console-clock" id="console-clock">${formatClockNow()}</span>
      <button type="button" class="console-exit-btn" id="btn-console-exit" title="Exit Console Mode (Esc / F11)">
        <span>Desktop</span>
      </button>
    </div>
  `;

  const selected =
    visibleGames.find((g) => g.id === state.selectedGameId) ?? visibleGames[0] ?? null;

  if (!selected) {
    clearConsoleHeroRotationTimer();
    activeConsoleFocusedGameId = null;
    ribbonSection.hidden = true;
    currentConsoleRibbonSig = "";
    lastRenderedConsoleGameId = null;
    hero.classList.remove("is-switching");
    hero.innerHTML = `
      <div class="console-empty">
        <h2>No titles in ${escapeHtml(FILTER_TITLES[state.activeFilter])}</h2>
        <p>Press <strong>L1</strong> / <strong>R1</strong> or select another category pill above to browse your library.</p>
      </div>
    `;
    footer.innerHTML = `
      <div class="console-hints">
        <span class="console-hint-item"><span class="console-keycap">L1 / R1</span><span>Filter</span></span>
        <span class="console-hint-item"><span class="console-keycap">O / B</span><span>Exit</span></span>
      </div>
      <div class="console-counter">0 / 0</div>
    `;
    return;
  }

  ribbonSection.hidden = false;
  const focusedCover = getCoverUrl(selected);
  updateConsoleBackdrop(selected, focusedCover);

  const nextSig = visibleGames
    .map(
      (g) =>
        `${g.id}:${getCoverUrl(g)}:${g.favorite ? 1 : 0}:${state.runningGameId === g.id ? 1 : 0}`
    )
    .join("|");

  if (nextSig !== currentConsoleRibbonSig) {
    currentConsoleRibbonSig = nextSig;
    ribbon.innerHTML = visibleGames
      .map((g) => {
        const isSel = g.id === selected.id;
        const isRun = g.id === state.runningGameId;
        const cover = getCoverUrl(g);
        const fallback = getFallbackCoverUrl(g);
        const landscape = isLandscapeCoverUrl(cover);
        return `
          <button
            type="button"
            class="console-tile${landscape ? " is-landscape" : ""}"
            role="option"
            data-console-game-id="${escapeHtml(g.id)}"
            aria-selected="${isSel ? "true" : "false"}"
            aria-label="${escapeHtml(g.title)}"
          >
            <img class="console-tile-bg" src="${cover}" data-fallback="${fallback}" alt="" aria-hidden="true" />
            <img class="console-tile-img" src="${cover}" data-fallback="${fallback}" alt="" loading="lazy" />
            ${g.favorite ? `<span class="console-tile-fav" aria-hidden="true">${icons.starFilled}</span>` : ""}
            ${isRun ? `<span class="console-tile-running">RUN</span>` : ""}
          </button>
        `;
      })
      .join("");
  } else {
    for (const node of Array.from(ribbon.querySelectorAll<HTMLElement>(".console-tile"))) {
      const isSel = node.dataset.consoleGameId === selected.id;
      node.setAttribute("aria-selected", isSel ? "true" : "false");
    }
  }

  const focusedTile = ribbon.querySelector<HTMLElement>(
    `[data-console-game-id="${CSS.escape(selected.id)}"]`
  );
  focusedTile?.scrollIntoView({ behavior: "smooth", inline: "center", block: "nearest" });

  const isHeroSwitching =
    lastRenderedConsoleGameId !== null && lastRenderedConsoleGameId !== selected.id;
  lastRenderedConsoleGameId = selected.id;

  const isRunning = state.runningGameId === selected.id;
  const hrs = effectivePlaytimeHours(selected);
  const playtimeText = hrs * 60 < 60 ? formatPlaytime(hrs) : `${hrs.toFixed(1)} h`;
  const playLabel = isRunning ? "Stop" : selected.installed ? "Play" : "Install / Launch";
  const playIcon = isRunning ? icons.stop : icons.play;
  const fpsStatHtml =
    selected.avgFps !== null
      ? `<span class="console-stat-sep" aria-hidden="true">&middot;</span><span class="console-stat-item"><span class="console-stat-label">Avg. FPS</span><span class="console-stat-val">${Math.round(selected.avgFps)} fps</span></span>`
      : "";

  const isLaunchingPulse = Date.now() < consoleLaunchPulseUntil;

  hero.classList.remove("is-switching");
  if (isHeroSwitching) {
    // Minimal class reflow re-triggers staggered hero child animations without touching the ribbon
    void hero.offsetWidth;
    hero.classList.add("is-switching");
  }

  hero.innerHTML = `
    <div class="console-hero-badges">
      ${renderPlatformPill(selected.platform)}
      <span class="console-source-text">${escapeHtml(selected.sourceLabel)}</span>
      ${isRunning ? `<span class="console-running-pill">Running</span>` : ""}
      ${selected.favorite ? `<span class="console-fav-pill">${icons.starFilled}<span>Favorite</span></span>` : ""}
    </div>
    <h1 class="console-hero-title">${escapeHtml(selected.title)}</h1>
    <div class="console-hero-stats">
      <span class="console-stat-item"><span class="console-stat-label">Playtime</span><span class="console-stat-val">${escapeHtml(playtimeText)}</span></span>
      ${fpsStatHtml}
      <span class="console-stat-sep" aria-hidden="true">&middot;</span>
      <span class="console-stat-item"><span class="console-stat-label">Last Played</span><span class="console-stat-val">${escapeHtml(formatLastPlayed(selected.lastPlayedIso))}</span></span>
    </div>
    <div class="console-hero-actions">
      <button type="button" class="console-play-btn${isLaunchingPulse ? " is-launching" : ""}" id="btn-console-play">
        ${playIcon}
        <span>${playLabel}</span>
      </button>
      <button type="button" class="console-sec-btn" id="btn-console-fav">
        ${selected.favorite ? icons.starFilled : icons.pin}
        <span>${selected.favorite ? "Favorited" : "Favorite"}</span>
      </button>
    </div>
  `;

  const selIdx = visibleGames.findIndex((g) => g.id === selected.id);
  footer.innerHTML = `
    <div class="console-hints" aria-label="Controller and keyboard shortcuts">
      <span class="console-hint-item"><span class="console-keycap">D-Pad</span><span>Move</span></span>
      <span class="console-hint-item"><span class="console-keycap">X / A</span><span>Play</span></span>
      <span class="console-hint-item"><span class="console-keycap">&#9651; / Y</span><span>Favorite</span></span>
      <span class="console-hint-item"><span class="console-keycap">L1 / R1</span><span>Filter</span></span>
      <span class="console-hint-item"><span class="console-keycap">O / B</span><span>Exit</span></span>
    </div>
    <div class="console-counter">${selIdx + 1} / ${visibleGames.length}</div>
  `;
}

async function triggerPlayWithConsolePulse(): Promise<void> {
  if (state.consoleMode) {
    consoleLaunchPulseUntil = Date.now() + 450;
    const playBtn = document.getElementById("btn-console-play");
    if (playBtn) {
      playBtn.classList.remove("is-launching");
      void playBtn.offsetWidth;
      playBtn.classList.add("is-launching");
    }
    window.setTimeout(() => {
      if (Date.now() >= consoleLaunchPulseUntil) {
        document.getElementById("btn-console-play")?.classList.remove("is-launching");
      }
    }, 460);
  }
  await handlePlayOrStop();
}

async function setConsoleMode(enabled: boolean): Promise<void> {
  if (state.consoleMode === enabled) return;
  state.consoleMode = enabled;
  closeContextMenu();
  state.moreMenuOpen = false;
  state.sidebarDrawerOpen = false;
  state.inspectorDrawerOpen = false;
  if (enabled) {
    state.modal = { kind: "none" };
    // Reset lastRenderedConsoleGameId so initial enter uses the container enter transition cleanly
    lastRenderedConsoleGameId = null;
    activeConsoleFocusedGameId = null;
    if (!CONSOLE_FILTERS.some((f) => f.key === state.activeFilter)) {
      state.activeFilter = "installed";
    }
  } else {
    clearConsoleHeroRotationTimer();
    activeConsoleFocusedGameId = null;
  }
  updateWorkspaceRegions();
  await setAppFullscreen(enabled);
}

async function toggleSelectedGameFavorite(): Promise<void> {
  const game = state.games.find((g) => g.id === state.selectedGameId);
  if (!game || game.blacklisted) return;
  game.favorite = !game.favorite;
  await persistGames(state.games, state.catalogOrigin);
  pushToast(
    game.favorite
      ? `Added ${game.title} to Favorites`
      : `Removed ${game.title} from Favorites`
  );
  updateWorkspaceRegions();
}

function cycleCategoryFilter(delta: -1 | 1): void {
  const curIdx = CONSOLE_FILTERS.findIndex((f) => f.key === state.activeFilter);
  const baseIdx = curIdx < 0 ? 0 : curIdx;
  const nextIdx = (baseIdx + delta + CONSOLE_FILTERS.length) % CONSOLE_FILTERS.length;
  state.activeFilter = CONSOLE_FILTERS[nextIdx].key;
  closeContextMenu();
  updateWorkspaceRegions();
}

function moveGameSelection(dir: GamepadDirection, preserveDomItemFocus = false): void {
  const visible = getVisibleGames();
  if (visible.length === 0) return;
  closeContextMenu();

  const curIdx = visible.findIndex((g) => g.id === state.selectedGameId);
  let nextIdx = curIdx < 0 ? 0 : curIdx;

  if (curIdx >= 0) {
    if (state.consoleMode) {
      if (dir === "right" || dir === "down") {
        nextIdx = Math.min(visible.length - 1, curIdx + 1);
      } else {
        nextIdx = Math.max(0, curIdx - 1);
      }
    } else {
      let step = 1;
      if (state.viewMode === "grid" && (dir === "down" || dir === "up")) {
        const cards = Array.from(
          document.querySelectorAll<HTMLElement>(".poster-grid .poster-card")
        );
        if (cards.length > 1) {
          const firstTop = cards[0].offsetTop;
          let cols = 1;
          while (cols < cards.length && Math.abs(cards[cols].offsetTop - firstTop) < 8) {
            cols += 1;
          }
          step = cols;
        }
      }

      if (dir === "right" || dir === "down") {
        nextIdx = Math.min(visible.length - 1, curIdx + step);
      } else {
        nextIdx = Math.max(0, curIdx - step);
      }
    }
  }

  const targetGame = visible[nextIdx];
  if (!targetGame) return;
  selectGame(targetGame.id, false);

  if (!state.consoleMode) {
    const newEl = document.querySelector<HTMLElement>(
      `[data-game-id="${CSS.escape(targetGame.id)}"]`
    );
    newEl?.scrollIntoView({ block: "nearest" });
    if (preserveDomItemFocus) {
      newEl?.focus({ preventScroll: true });
    }
  }
}

function renderContextMenu(): void {
  const root = document.getElementById("context-menu-root");
  if (!root) return;
  if (!state.contextMenu) {
    root.innerHTML = "";
    return;
  }
  const game = state.games.find((g) => g.id === state.contextMenu?.gameId);
  if (!game) {
    state.contextMenu = null;
    root.innerHTML = "";
    return;
  }

  const isRunning = state.runningGameId === game.id;
  const playLabel = isRunning ? "Stop" : "Play";
  const playIcon = isRunning ? icons.stop : icons.play;
  const favLabel = game.favorite ? "Remove from Favorites" : "Add to Favorites";
  const hideLabel = game.hidden ? "Unhide Game" : "Hide Game";
  const hideIcon = game.hidden ? icons.unhide : icons.hide;

  root.innerHTML = `
    <div
      class="context-menu"
      id="game-context-menu"
      role="menu"
      aria-label="${escapeHtml(game.title)} actions"
      style="left:${Math.round(state.contextMenu.x)}px;top:${Math.round(state.contextMenu.y)}px"
    >
      <div class="context-menu-header">${escapeHtml(game.title)}</div>
      <button type="button" class="context-menu-item" role="menuitem" data-ctx-action="play">
        <span class="context-menu-icon">${playIcon}</span>
        <span>${playLabel}</span>
      </button>
      <button type="button" class="context-menu-item" role="menuitem" data-ctx-action="toggle-favorite">
        <span class="context-menu-icon">${icons.pin}</span>
        <span>${favLabel}</span>
      </button>
      <button type="button" class="context-menu-item" role="menuitem" data-ctx-action="change-cover">
        <span class="context-menu-icon">${icons.grid}</span>
        <span>Change Cover...</span>
      </button>
      <button type="button" class="context-menu-item" role="menuitem" data-ctx-action="open-folder">
        <span class="context-menu-icon">${icons.folder}</span>
        <span>Open Folder</span>
      </button>
      <div class="context-menu-sep" role="separator"></div>
      <button type="button" class="context-menu-item" role="menuitem" data-ctx-action="toggle-hide">
        <span class="context-menu-icon">${hideIcon}</span>
        <span>${hideLabel}</span>
      </button>
    </div>
  `;
}

function closeContextMenu(): void {
  if (!state.contextMenu) return;
  state.contextMenu = null;
  renderContextMenu();
}

function renderToastRegion(): void {
  const el = document.getElementById("toast-region");
  if (!el) return;

  const activeIds = new Set(state.toasts.map((t) => String(t.id)));
  for (const child of Array.from(el.children)) {
    const htmlChild = child as HTMLElement;
    if (!activeIds.has(htmlChild.dataset.toastId ?? "")) {
      htmlChild.remove();
    }
  }

  for (const t of state.toasts) {
    const key = String(t.id);
    let node = el.querySelector<HTMLElement>(`[data-toast-id="${key}"]`);
    if (!node) {
      node = document.createElement("div");
      node.dataset.toastId = key;
      node.className = `toast-msg${t.tone === "error" ? " toast-msg-error" : ""}`;
      node.textContent = t.text;
      el.appendChild(node);
    }
    node.classList.toggle("is-leaving", Boolean(t.leaving));
  }
}

function syncHeaderControls(): void {
  const searchInput = document.getElementById("global-search") as HTMLInputElement | null;
  if (searchInput && searchInput.value !== state.searchQuery) {
    searchInput.value = state.searchQuery;
  }
  const kbdHint = document.getElementById("search-kbd-hint");
  const clearBtn = document.getElementById("btn-clear-search");
  const hasQuery = state.searchQuery.length > 0;
  if (kbdHint) kbdHint.hidden = hasQuery;
  if (clearBtn) clearBtn.hidden = !hasQuery;

  const gridBtn = document.getElementById("btn-view-grid");
  const listBtn = document.getElementById("btn-view-list");
  if (gridBtn) gridBtn.setAttribute("aria-pressed", state.viewMode === "grid" ? "true" : "false");
  if (listBtn) listBtn.setAttribute("aria-pressed", state.viewMode === "list" ? "true" : "false");

  const syncBtn = document.getElementById("btn-sync") as HTMLButtonElement | null;
  const syncIconWrap = document.getElementById("sync-icon-wrap");
  const syncLabel = document.getElementById("sync-btn-label");
  const busySyncOrCovers = state.isSyncing || state.coverProgress !== null;
  if (syncBtn) syncBtn.disabled = busySyncOrCovers;
  if (syncIconWrap) syncIconWrap.classList.toggle("sync-spinning", busySyncOrCovers);
  if (syncLabel) {
    if (state.isSyncing) {
      syncLabel.textContent = "Syncing...";
    } else if (state.coverProgress) {
      syncLabel.textContent = `Covers ${state.coverProgress.done}/${state.coverProgress.total}`;
    } else {
      syncLabel.textContent = "Sync";
    }
  }

  const scrim = document.getElementById("drawer-scrim");
  if (scrim) {
    scrim.classList.toggle("is-visible", state.sidebarDrawerOpen || state.inspectorDrawerOpen);
  }
}

function updateWorkspaceRegions(): void {
  const visibleGames = getVisibleGames();
  ensureValidSelection(visibleGames);
  syncHeaderControls();
  renderSidebar();
  renderMainPane(visibleGames);
  renderInspector();
  renderStatusStrip();
  renderModal();
  renderContextMenu();
  renderConsoleOverlay(visibleGames);
}

type SyncScope = "all" | "steam" | "epic" | "amd";

async function runLibrarySync(simulateError = false, scope: SyncScope = "all"): Promise<void> {
  if (state.isSyncing || state.coverProgress !== null) return;
  state.isSyncing = true;
  state.syncError = null;
  updateWorkspaceRegions();

  await new Promise((resolve) => window.setTimeout(resolve, 260));

  if (simulateError) {
    state.isSyncing = false;
    state.syncError =
      "AMD Adrenalin telemetry pipe timed out while reading frame log. Store manifests remain cached.";
    pushToast(state.syncError, "error");
    updateWorkspaceRegions();
    return;
  }

  try {
    if (isTauriRuntime()) {
      const prevCount = state.games.length;
      const res =
        scope === "steam"
          ? await syncSteam()
          : scope === "epic"
            ? await syncEpic()
            : scope === "amd"
              ? await syncAmd()
              : await syncAll();

      if (res) {
        state.games = res.games;
        state.lastSyncReport = res.report;
        state.catalogOrigin = "sqlite";
        state.amdSyncLabel = res.report.amdStatusLabel;
        const delta = state.games.length - prevCount;
        if (res.report.warnings.length > 0) {
          pushToast(res.report.warnings[0]);
        } else {
          pushToast(
            delta > 0
              ? `Synced ${scope.toUpperCase()} (${delta} new ${delta === 1 ? "title" : "titles"} added)`
              : `Synced ${scope.toUpperCase()} library`
          );
        }
      }
    } else {
      state.amdSyncLabel = `synced ${formatClockNow()}`;
      pushToast(`Refreshed [DEMO] preview (${scope.toUpperCase()})`);
    }
  } catch (err) {
    state.syncError = `Sync failed: ${String(err)}`;
    pushToast(state.syncError, "error");
  } finally {
    state.isSyncing = false;
    heroAttemptedIds.clear();
    updateWorkspaceRegions();
    void hydrateCovers();
  }
}

async function handlePlayOrStop(): Promise<void> {
  const game = state.games.find((g) => g.id === state.selectedGameId);
  if (!game) return;

  if (state.runningGameId === game.id) {
    if (isTauriRuntime()) {
      const res = await stopGameProcess();
      if (!res.ok) pushToast(res.message, "error");
      return; // game-running-changed clears the state once the process exits
    }
    state.runningGameId = null;
    pushToast(`Stopped ${game.title}`);
    updateWorkspaceRegions();
    return;
  }

  const exe = state.draftExe.trim() || game.executable;
  const args = state.draftArgs.trim();
  if (isTauriRuntime() && (exe !== game.executable || args !== game.launchArgs)) {
    game.executable = exe;
    game.launchArgs = args;
    await persistGames(state.games, state.catalogOrigin);
  }
  const result = await launchGameProcess(game.id, exe, args);
  if (!result.ok) {
    state.syncError = result.message;
    pushToast(result.message, "error");
    updateWorkspaceRegions();
    return;
  }

  state.runningGameId = game.id;
  game.lastPlayedIso = new Date().toISOString();
  if (!isTauriRuntime()) await persistGames(state.games, state.catalogOrigin);
  pushToast(`Running ${game.title}`);
  updateWorkspaceRegions();
}

const coverPathById = new Map<string, string>();
const coverInFlight = new Set<string>();

async function hydrateHeroBackdrops(): Promise<void> {
  if (!isTauriRuntime()) return;
  for (const g of state.games) {
    syncCachedHeroPathsOnGame(g);
  }
  const queue = state.games.filter(
    (g) =>
      (!g.heroPaths || g.heroPaths.length === 0) &&
      !heroAttemptedIds.has(g.id) &&
      canFetchHeroBackdrop(g)
  );
  if (queue.length === 0) return;

  const worker = async (): Promise<void> => {
    for (let g = queue.shift(); g; g = queue.shift()) {
      await requestHeroBackdropOnce(g);
    }
  };
  await Promise.all([worker(), worker()]);
}

async function hydrateCovers(): Promise<void> {
  if (!isTauriRuntime()) return;
  for (const g of state.games) {
    const known = coverPathById.get(g.id);
    if (known) g.cachedCoverPath = known;
    syncCachedHeroPathsOnGame(g);
  }
  const pending = state.games.filter(
    (g) =>
      !g.blacklisted &&
      !g.customCoverUrl?.trim() &&
      !g.cachedCoverPath &&
      !coverInFlight.has(g.id)
  );
  if (pending.length === 0) {
    void hydrateHeroBackdrops();
    return;
  }

  state.coverProgress = { done: 0, total: pending.length };
  syncHeaderControls();

  let changed = false;
  const queue = [...pending];
  const worker = async (): Promise<void> => {
    for (let g = queue.shift(); g; g = queue.shift()) {
      coverInFlight.add(g.id);
      try {
        const path = await ensureGameCover(g.id);
        if (path) {
          coverPathById.set(g.id, path);
          g.cachedCoverPath = path;
          changed = true;
        }
      } finally {
        coverInFlight.delete(g.id);
        if (state.coverProgress) {
          state.coverProgress.done = Math.min(
            state.coverProgress.total,
            state.coverProgress.done + 1
          );
          syncHeaderControls();
        }
      }
    }
  };
  try {
    await Promise.all([worker(), worker(), worker(), worker()]);
  } finally {
    state.coverProgress = null;
    syncHeaderControls();
  }
  if (changed) updateWorkspaceRegions();
  void hydrateHeroBackdrops();
}

async function applyCustomCoverPicker(game: GameEntry): Promise<void> {
  try {
    const chosen = await pickCustomCover(game.id);
    if (!chosen) return;
    game.customCoverUrl = chosen;
    game.coverCacheBust = Date.now();
    updateWorkspaceRegions();
    pushToast(`Updated cover for ${game.title}`);
  } catch (err) {
    pushToast(`Cover update failed: ${String(err)}`, "error");
  }
}

async function applyResetCustomCover(game: GameEntry): Promise<void> {
  try {
    const restoredPath = await resetCustomCover(game.id);
    game.customCoverUrl = undefined;
    if (restoredPath) {
      coverPathById.set(game.id, restoredPath);
      game.cachedCoverPath = restoredPath;
    } else {
      coverPathById.delete(game.id);
      game.cachedCoverPath = undefined;
    }
    game.coverCacheBust = Date.now();
    updateWorkspaceRegions();
    pushToast(`Reset cover for ${game.title}`);
  } catch (err) {
    pushToast(`Reset cover failed: ${String(err)}`, "error");
  }
}

async function wireGameEvents(): Promise<void> {
  await subscribeGameEvents({
    onRunningChanged: (game) => {
      state.runningGameId = game?.id ?? null;
      updateWorkspaceRegions();
    },
    onSessionEnded: (ended) => {
      const game = state.games.find((g) => g.id === ended.id);
      if (game) {
        game.localPlaytimeMin = ended.localPlaytimeMin;
        game.lastPlayedIso = ended.lastPlayedIso;
        game.playtimeHours = effectivePlaytimeHours(game);
      }
      pushToast(`${ended.title}: +${ended.minutes} min played`);
      updateWorkspaceRegions();
    },
  });
  const running = await getRunningGame();
  if (running) {
    state.runningGameId = running.id;
    updateWorkspaceRegions();
  }
}

function attachDelegatedEvents(): void {
  const app = document.getElementById("app");
  if (!app) return;

  const searchInput = document.getElementById("global-search") as HTMLInputElement | null;
  searchInput?.addEventListener("input", () => {
    state.searchQuery = searchInput.value;
    updateWorkspaceRegions();
  });

  app.addEventListener("click", async (ev) => {
    const target = ev.target as HTMLElement | null;
    if (!target) return;

    const ctxBtn = target.closest("[data-ctx-action]") as HTMLElement | null;
    if (ctxBtn && state.contextMenu) {
      const act = ctxBtn.dataset.ctxAction;
      const game = state.games.find((g) => g.id === state.contextMenu?.gameId);
      closeContextMenu();
      if (!game) return;
      selectGame(game.id, false);

      if (act === "play") {
        await handlePlayOrStop();
      } else if (act === "toggle-favorite") {
        game.favorite = !game.favorite;
        await persistGames(state.games, state.catalogOrigin);
        pushToast(
          game.favorite
            ? `Added ${game.title} to Favorites`
            : `Removed ${game.title} from Favorites`
        );
        updateWorkspaceRegions();
      } else if (act === "change-cover") {
        await applyCustomCoverPicker(game);
      } else if (act === "open-folder") {
        const res = isTauriRuntime()
          ? await openGameDir(game.id)
          : await openFolderTarget(game.installDir || game.executable);
        pushToast(res.message, res.ok ? "info" : "error");
      } else if (act === "toggle-hide") {
        game.hidden = !game.hidden;
        await persistGames(state.games, state.catalogOrigin);
        pushToast(
          game.hidden
            ? `Moved ${game.title} to Hidden`
            : `Restored ${game.title} to Library`
        );
        updateWorkspaceRegions();
      }
      return;
    }

    if (state.contextMenu && !target.closest("#game-context-menu")) {
      closeContextMenu();
    }

    if (state.moreMenuOpen && !target.closest("#btn-inspector-more") && !target.closest(".more-menu")) {
      state.moreMenuOpen = false;
      renderInspector();
    }

    if (target.closest("#btn-toggle-sidebar")) {
      state.sidebarDrawerOpen = !state.sidebarDrawerOpen;
      state.inspectorDrawerOpen = false;
      updateWorkspaceRegions();
      return;
    }

    if (target.closest("#btn-close-sidebar")) {
      state.sidebarDrawerOpen = false;
      updateWorkspaceRegions();
      return;
    }

    if (target.closest("#btn-toggle-inspector")) {
      state.inspectorDrawerOpen = !state.inspectorDrawerOpen;
      state.sidebarDrawerOpen = false;
      updateWorkspaceRegions();
      return;
    }

    if (target.closest("#btn-close-inspector")) {
      state.inspectorDrawerOpen = false;
      updateWorkspaceRegions();
      return;
    }

    if (target.closest("#drawer-scrim")) {
      state.sidebarDrawerOpen = false;
      state.inspectorDrawerOpen = false;
      updateWorkspaceRegions();
      return;
    }

    if (target.closest("#btn-clear-search")) {
      state.searchQuery = "";
      updateWorkspaceRegions();
      searchInput?.focus();
      return;
    }

    if (target.closest("#btn-sync") || target.closest("#btn-retry-sync")) {
      await runLibrarySync(false);
      return;
    }

    if (target.closest("#btn-dismiss-error")) {
      state.syncError = null;
      updateWorkspaceRegions();
      return;
    }

    if (target.closest("#btn-view-grid")) {
      state.viewMode = "grid";
      updateWorkspaceRegions();
      return;
    }

    if (target.closest("#btn-view-list")) {
      state.viewMode = "list";
      updateWorkspaceRegions();
      return;
    }

    if (target.closest("#btn-console-mode")) {
      await setConsoleMode(!state.consoleMode);
      return;
    }

    if (target.closest("#btn-console-exit")) {
      await setConsoleMode(false);
      return;
    }

    if (target.closest("#btn-console-play")) {
      await triggerPlayWithConsolePulse();
      return;
    }

    if (target.closest("#btn-console-fav")) {
      await toggleSelectedGameFavorite();
      return;
    }

    const consoleFilterBtn = target.closest("[data-console-filter]") as HTMLElement | null;
    if (consoleFilterBtn) {
      const key = consoleFilterBtn.dataset.consoleFilter as FilterKey | undefined;
      if (key) {
        state.activeFilter = key;
        updateWorkspaceRegions();
      }
      return;
    }

    const consoleTile = target.closest("[data-console-game-id]") as HTMLElement | null;
    if (consoleTile?.dataset.consoleGameId) {
      const gid = consoleTile.dataset.consoleGameId;
      if (state.selectedGameId === gid) {
        await triggerPlayWithConsolePulse();
      } else {
        selectGame(gid, false);
      }
      return;
    }

    if (target.closest("#win-minimize")) {
      const handled = await minimizeAppWindow();
      if (!handled) pushToast("Minimize control active in Tauri desktop shell");
      return;
    }

    if (target.closest("#win-maximize")) {
      const handled = await toggleMaximizeAppWindow();
      if (!handled) pushToast("Maximize control active in Tauri desktop shell");
      return;
    }

    if (target.closest("#win-close")) {
      const handled = await closeAppWindow();
      if (!handled) pushToast("Close control active in Tauri desktop shell");
      return;
    }

    const filterBtn = target.closest("[data-filter]") as HTMLElement | null;
    if (filterBtn) {
      const key = filterBtn.dataset.filter as FilterKey | undefined;
      if (key) {
        state.activeFilter = key;
        state.sidebarDrawerOpen = false;
        updateWorkspaceRegions();
      }
      return;
    }

    if (target.closest("#btn-open-settings")) {
      state.sidebarDrawerOpen = false;
      state.webhookRevealed = false;
      state.backupError = null;
      if (isTauriRuntime()) {
        try {
          state.backupSettings = await getBackupSettings();
        } catch {
          // Keep cached settings in memory if DB read fails.
        }
      }
      state.modal = { kind: "settings" };
      renderModal();
      return;
    }

    if (target.closest("#btn-open-add-game")) {
      state.sidebarDrawerOpen = false;
      state.modal = { kind: "add-game" };
      renderModal();
      return;
    }

    if (target.closest("#btn-sort-dir")) {
      state.sortDir = state.sortDir === "asc" ? "desc" : "asc";
      updateWorkspaceRegions();
      return;
    }

    const sortColBtn = target.closest("[data-sort-col]") as HTMLElement | null;
    if (sortColBtn) {
      const col = sortColBtn.dataset.sortCol as SortKey | undefined;
      if (col) {
        if (state.sortKey === col) {
          state.sortDir = state.sortDir === "asc" ? "desc" : "asc";
        } else {
          state.sortKey = col;
          state.sortDir = col === "title" || col === "platform" ? "asc" : "desc";
        }
        updateWorkspaceRegions();
      }
      return;
    }

    const emptyAction = target.closest("[data-empty-action]") as HTMLElement | null;
    if (emptyAction) {
      const act = emptyAction.dataset.emptyAction;
      if (act === "clear-search") {
        state.searchQuery = "";
        updateWorkspaceRegions();
      } else if (act === "sync") {
        await runLibrarySync(false);
      } else if (act === "add-game") {
        state.modal = { kind: "add-game" };
        renderModal();
      } else if (act === "load-demo" && !isTauriRuntime()) {
        state.games = structuredClone(INITIAL_GAMES);
        state.catalogOrigin = "demo";
        await persistGames(state.games, state.catalogOrigin);
        updateWorkspaceRegions();
        pushToast("Loaded [DEMO] browser preview catalog");
      } else if (act === "show-all") {
        state.activeFilter = "all";
        updateWorkspaceRegions();
      }
      return;
    }

    const quickPlayBtn = target.closest("[data-quick-play]") as HTMLElement | null;
    if (quickPlayBtn) {
      const gid = quickPlayBtn.dataset.quickPlay;
      if (gid) {
        selectGame(gid, false);
        await handlePlayOrStop();
      }
      return;
    }

    const cardOrRow = target.closest("[data-game-id]") as HTMLElement | null;
    if (cardOrRow) {
      const gid = cardOrRow.dataset.gameId;
      if (gid) {
        selectGame(gid, true);
      }
      return;
    }

    if (target.closest("#btn-inspector-play")) {
      await handlePlayOrStop();
      return;
    }

    if (target.closest("#btn-inspector-folder")) {
      const game = state.games.find((g) => g.id === state.selectedGameId);
      if (game) {
        const res = isTauriRuntime()
          ? await openGameDir(game.id)
          : await openFolderTarget(game.installDir || game.executable);
        pushToast(res.message, res.ok ? "info" : "error");
      }
      return;
    }

    if (target.closest("#btn-inspector-hide")) {
      const game = state.games.find((g) => g.id === state.selectedGameId);
      if (game) {
        game.hidden = !game.hidden;
        await persistGames(state.games, state.catalogOrigin);
        pushToast(game.hidden ? `Moved ${game.title} to Hidden` : `Restored ${game.title} to Library`);
        updateWorkspaceRegions();
      }
      return;
    }

    if (target.closest("#btn-inspector-more")) {
      state.moreMenuOpen = !state.moreMenuOpen;
      renderInspector();
      return;
    }

    const inspectorAction = target.closest("[data-inspector-action]") as HTMLElement | null;
    if (inspectorAction) {
      const game = state.games.find((g) => g.id === state.selectedGameId);
      if (!game) return;
      const act = inspectorAction.dataset.inspectorAction;
      state.moreMenuOpen = false;

      if (act === "toggle-favorite") {
        game.favorite = !game.favorite;
        await persistGames(state.games, state.catalogOrigin);
        pushToast(game.favorite ? `Added ${game.title} to Favorites` : `Removed ${game.title} from Favorites`);
        updateWorkspaceRegions();
      } else if (act === "toggle-installed") {
        game.installed = !game.installed;
        await persistGames(state.games, state.catalogOrigin);
        pushToast(game.installed ? `Marked ${game.title} as installed` : `Marked ${game.title} as not installed`);
        updateWorkspaceRegions();
      } else if (act === "change-cover") {
        await applyCustomCoverPicker(game);
      } else if (act === "reset-cover") {
        await applyResetCustomCover(game);
      } else if (act === "edit-metadata") {
        state.modal = { kind: "edit-metadata", gameId: game.id };
        renderModal();
      } else if (act === "open-merge") {
        state.modal = { kind: "merge", gameId: game.id };
        renderModal();
      } else if (act === "toggle-blacklist") {
        game.blacklisted = !game.blacklisted;
        if (game.blacklisted) game.favorite = false;
        await persistGames(state.games, state.catalogOrigin);
        pushToast(
          game.blacklisted
            ? `Added ${game.title} to Blacklist`
            : `Restored ${game.title} from Blacklist`
        );
        updateWorkspaceRegions();
        if (!game.blacklisted) void hydrateCovers();
      }
      return;
    }

    if (target.closest("#btn-pick-cover-modal") && state.modal.kind === "edit-metadata") {
      const game = state.games.find((g) => g.id === (state.modal as { gameId: string }).gameId);
      if (game) {
        try {
          const chosen = await pickCustomCover(game.id);
          if (chosen) {
            game.customCoverUrl = chosen;
            game.coverCacheBust = Date.now();
            const input = document.getElementById("meta-cover") as HTMLInputElement | null;
            if (input) input.value = chosen;
            renderSidebar();
            renderMainPane(getVisibleGames());
            renderInspector();
            pushToast(`Updated cover for ${game.title}`);
          }
        } catch (err) {
          pushToast(`Cover update failed: ${String(err)}`);
        }
      }
      return;
    }

    if (target.closest("#btn-reset-cover-modal") && state.modal.kind === "edit-metadata") {
      const game = state.games.find((g) => g.id === (state.modal as { gameId: string }).gameId);
      if (game) {
        await applyResetCustomCover(game);
        const input = document.getElementById("meta-cover") as HTMLInputElement | null;
        if (input) input.value = "";
      }
      return;
    }

    if (target.closest("[data-modal-close]") || target.id === "modal-backdrop") {
      state.modal = { kind: "none" };
      renderModal();
      return;
    }

    const syncScopeBtn = target.closest("[data-sync-scope]") as HTMLElement | null;
    if (syncScopeBtn) {
      const scope = (syncScopeBtn.dataset.syncScope as SyncScope | undefined) ?? "all";
      state.modal = { kind: "none" };
      renderModal();
      await runLibrarySync(false, scope);
      return;
    }

    if (target.closest("#btn-save-sync-settings")) {
      const sid = (document.getElementById("settings-steam-id64") as HTMLInputElement | null)?.value ?? "";
      const skey = (document.getElementById("settings-steam-key") as HTMLInputElement | null)?.value ?? "";
      const amdPath = (document.getElementById("settings-amd-path") as HTMLInputElement | null)?.value ?? "";
      const sgdbKey = (document.getElementById("settings-steamgriddb-key") as HTMLInputElement | null)?.value ?? "";
      state.syncSettings = {
        steamId64: sid.trim(),
        steamApiKey: skey.trim(),
        amdGmdbPath: amdPath.trim(),
        steamgriddbApiKey: sgdbKey.trim(),
      };
      await saveSyncSettings(state.syncSettings);
      heroAttemptedIds.clear();
      pushToast("Saved scanner settings");
      void hydrateCovers();
      return;
    }

    if (target.closest("#btn-toggle-webhook-vis")) {
      state.webhookRevealed = !state.webhookRevealed;
      const whInput = document.getElementById("settings-discord-webhook") as HTMLInputElement | null;
      const toggleBtn = document.getElementById("btn-toggle-webhook-vis");
      if (whInput) {
        whInput.type = state.webhookRevealed ? "text" : "password";
      }
      if (toggleBtn) {
        toggleBtn.textContent = state.webhookRevealed ? "Hide" : "Show";
        toggleBtn.setAttribute("aria-pressed", state.webhookRevealed ? "true" : "false");
      }
      return;
    }

    if (target.closest("#btn-export-sync-json")) {
      if (state.backupBusy !== "none") return;
      syncOpenSettingsDraftToState();
      state.backupBusy = "export";
      state.backupError = null;
      renderModal();
      try {
        const res = await exportSyncJson(state.games);
        if (res) {
          state.backupSettings.lastSyncStatus = `${res.statusText} (${res.path})`;
          pushToast(res.statusText);
        }
      } catch (err) {
        state.backupError = String(err);
        pushToast(state.backupError, "error");
      } finally {
        state.backupBusy = "none";
        renderModal();
      }
      return;
    }

    if (target.closest("#btn-import-sync-json")) {
      if (state.backupBusy !== "none") return;
      syncOpenSettingsDraftToState();
      state.backupBusy = "import";
      state.backupError = null;
      renderModal();
      try {
        const res = await importSyncJson();
        if (res) {
          state.games = res.games;
          state.catalogOrigin = "sqlite";
          state.backupSettings.lastSyncStatus = res.summary.statusText;
          pushToast(res.summary.statusText);
          state.backupBusy = "none";
          updateWorkspaceRegions();
          void hydrateCovers();
          return;
        }
      } catch (err) {
        state.backupError = String(err);
        pushToast(state.backupError, "error");
      } finally {
        state.backupBusy = "none";
        renderModal();
      }
      return;
    }

    if (target.closest("#btn-save-backup-settings")) {
      if (state.backupBusy !== "none") return;
      syncOpenSettingsDraftToState();
      state.backupBusy = "save";
      state.backupError = null;
      renderModal();
      try {
        const saved = await saveBackupSettings(
          state.backupSettings.discordWebhookUrl,
          state.backupSettings.autoBackupDiscord
        );
        state.backupSettings = saved;
        pushToast("Saved Discord backup settings");
      } catch (err) {
        state.backupError = String(err);
        pushToast(state.backupError, "error");
      } finally {
        state.backupBusy = "none";
        renderModal();
      }
      return;
    }

    if (target.closest("#btn-send-discord-backup")) {
      if (state.backupBusy !== "none") return;
      syncOpenSettingsDraftToState();
      state.backupBusy = "discord";
      state.backupError = null;
      renderModal();
      try {
        const saved = await saveBackupSettings(
          state.backupSettings.discordWebhookUrl,
          state.backupSettings.autoBackupDiscord
        );
        state.backupSettings = saved;
        const res = await sendDiscordBackup();
        state.backupSettings.lastSyncStatus = res.statusText;
        pushToast(res.statusText);
      } catch (err) {
        state.backupError = String(err);
        pushToast(state.backupError, "error");
      } finally {
        state.backupBusy = "none";
        renderModal();
      }
      return;
    }

    if (target.closest("#btn-reload-custom-css")) {
      state.customCssInfo = await loadOptionalCustomCss();
      renderModal();
      pushToast("Reloaded custom.css");
      return;
    }

    if (target.closest("#btn-starter-custom-css")) {
      state.customCssInfo = await createStarterCustomCssFile();
      renderModal();
      pushToast("Created starter custom.css");
      return;
    }

    if (target.closest("#btn-apply-custom-css")) {
      const textarea = document.getElementById("settings-custom-css") as HTMLTextAreaElement | null;
      if (textarea) {
        state.customCssInfo = await saveLocalCustomCss(textarea.value);
        pushToast("Applied custom.css override");
      }
      return;
    }

    if (target.closest("#btn-reset-demo") && !isTauriRuntime()) {
      state.games = structuredClone(INITIAL_GAMES);
      state.catalogOrigin = "demo";
      state.selectedGameId = state.games[0]?.id ?? null;
      state.modal = { kind: "none" };
      await persistGames(state.games, state.catalogOrigin);
      updateWorkspaceRegions();
      pushToast("Restored [DEMO] browser preview catalog");
      return;
    }

    if (target.closest("#btn-clear-library")) {
      state.games = [];
      state.catalogOrigin = isTauriRuntime() ? "sqlite" : "empty";
      state.selectedGameId = null;
      state.runningGameId = null;
      state.modal = { kind: "none" };
      await persistGames(state.games, state.catalogOrigin);
      updateWorkspaceRegions();
      pushToast("Cleared library");
      return;
    }

    if (target.closest("#btn-test-sync-error")) {
      state.modal = { kind: "none" };
      renderModal();
      await runLibrarySync(true);
      return;
    }
  });

  app.addEventListener("dblclick", async (ev) => {
    const target = ev.target as HTMLElement | null;
    if (target?.closest("[data-quick-play]")) return;
    const cardOrRow = target?.closest("[data-game-id]") as HTMLElement | null;
    if (cardOrRow?.dataset.gameId) {
      closeContextMenu();
      selectGame(cardOrRow.dataset.gameId, false);
      await handlePlayOrStop();
    }
  });

  app.addEventListener("contextmenu", (ev) => {
    const target = ev.target as HTMLElement | null;
    if (!target || state.modal.kind !== "none") return;
    const cardOrRow = target.closest("[data-game-id]") as HTMLElement | null;
    if (!cardOrRow?.dataset.gameId) {
      if (state.contextMenu) closeContextMenu();
      return;
    }
    ev.preventDefault();
    const gid = cardOrRow.dataset.gameId;
    state.moreMenuOpen = false;
    if (state.selectedGameId !== gid) {
      selectGame(gid, false);
    }
    const menuWidth = 208;
    const menuHeight = 206;
    const x = Math.max(8, Math.min(ev.clientX, window.innerWidth - menuWidth - 8));
    const y = Math.max(8, Math.min(ev.clientY, window.innerHeight - menuHeight - 8));
    state.contextMenu = { gameId: gid, x, y };
    renderContextMenu();
  });

  document.addEventListener(
    "scroll",
    () => {
      if (state.contextMenu) closeContextMenu();
    },
    true
  );
  window.addEventListener("resize", () => {
    if (state.contextMenu) closeContextMenu();
  });
  window.addEventListener("blur", () => {
    if (state.contextMenu) closeContextMenu();
    clearConsoleHeroRotationTimer();
  });
  window.addEventListener("focus", () => {
    if (state.consoleMode && state.selectedGameId) {
      const focused = state.games.find((g) => g.id === state.selectedGameId);
      if (focused) scheduleConsoleHeroRotation(focused);
    }
  });
  document.addEventListener("visibilitychange", () => {
    if (document.hidden) {
      clearConsoleHeroRotationTimer();
    } else if (state.consoleMode && state.selectedGameId) {
      const focused = state.games.find((g) => g.id === state.selectedGameId);
      if (focused) scheduleConsoleHeroRotation(focused);
    }
  });

  app.addEventListener("change", (ev) => {
    const target = ev.target as HTMLElement | null;
    if (target && target.id === "sort-select") {
      const select = target as HTMLSelectElement;
      state.sortKey = select.value as SortKey;
      updateWorkspaceRegions();
    }
  });

  app.addEventListener("input", (ev) => {
    const target = ev.target as HTMLElement | null;
    if (!target) return;
    if (target.id === "input-executable" || target.id === "input-launch-args") {
      const exeEl = document.getElementById("input-executable") as HTMLInputElement | null;
      const argsEl = document.getElementById("input-launch-args") as HTMLInputElement | null;
      state.draftExe = exeEl?.value ?? "";
      state.draftArgs = argsEl?.value ?? "";

      const game = state.games.find((g) => g.id === state.selectedGameId);
      const isDirty = Boolean(
        game && (state.draftExe !== game.executable || state.draftArgs !== game.launchArgs)
      );
      const hint = document.getElementById("launch-save-hint");
      const saveBtn = document.getElementById("btn-save-launch");
      if (hint) hint.textContent = isDirty ? "Unsaved changes" : "Launch config saved";
      if (saveBtn) saveBtn.classList.toggle("btn-primary", isDirty);
    }
  });

  app.addEventListener("submit", async (ev) => {
    const form = ev.target as HTMLFormElement | null;
    if (!form) return;
    ev.preventDefault();

    if (form.id === "inspector-launch-form") {
      const game = state.games.find((g) => g.id === state.selectedGameId);
      if (!game) return;
      game.executable = state.draftExe.trim();
      game.launchArgs = state.draftArgs.trim();
      if (!game.installed && game.executable.length > 0) {
        game.installed = true;
      }
      state.draftExe = game.executable;
      state.draftArgs = game.launchArgs;
      await persistGames(state.games, state.catalogOrigin);
      updateWorkspaceRegions();
      pushToast(`Saved launch config for ${game.title}`);
      return;
    }

    if (form.id === "form-edit-metadata" && state.modal.kind === "edit-metadata") {
      const targetId = state.modal.gameId;
      const game = state.games.find((g) => g.id === targetId);
      if (!game) return;

      const titleVal = (document.getElementById("meta-title") as HTMLInputElement).value.trim();
      const platformVal = (document.getElementById("meta-platform") as HTMLSelectElement)
        .value as PlatformCode;
      const sourceVal = (document.getElementById("meta-source") as HTMLInputElement).value.trim();
      const hoursVal = Number((document.getElementById("meta-hours") as HTMLInputElement).value);
      const fpsRaw = (document.getElementById("meta-fps") as HTMLInputElement).value.trim();
      const dirVal = (document.getElementById("meta-dir") as HTMLInputElement).value.trim();
      const coverVal = (document.getElementById("meta-cover") as HTMLInputElement).value.trim();

      if (titleVal) game.title = titleVal;
      game.platform = platformVal;
      game.sourceLabel = sourceVal || platformName(platformVal);
      game.playtimeHours = Number.isFinite(hoursVal) && hoursVal >= 0 ? hoursVal : 0;
      game.avgFps = fpsRaw ? Math.max(1, Number(fpsRaw)) : null;
      game.installDir = dirVal;
      if (game.customCoverUrl !== (coverVal || undefined)) {
        game.coverCacheBust = Date.now();
      }
      game.customCoverUrl = coverVal || undefined;

      state.modal = { kind: "none" };
      await persistGames(state.games, state.catalogOrigin);
      updateWorkspaceRegions();
      void hydrateCovers();
      pushToast(`Updated metadata for ${game.title}`);
      return;
    }

    if (form.id === "form-merge-game" && state.modal.kind === "merge") {
      const primaryId = state.modal.gameId;
      const primary = state.games.find((g) => g.id === primaryId);
      const select = document.getElementById("merge-target-select") as HTMLSelectElement | null;
      const secondaryId = select?.value;
      const secondary = state.games.find((g) => g.id === secondaryId);
      if (!primary || !secondary) return;

      const combinedPlatforms = new Set<PlatformCode>([
        primary.platform,
        ...(primary.mergedPlatforms ?? []),
        secondary.platform,
        ...(secondary.mergedPlatforms ?? []),
      ]);
      primary.playtimeHours += secondary.playtimeHours;
      primary.mergedPlatforms = Array.from(combinedPlatforms);
      primary.sourceLabel = `Merged · ${primary.mergedPlatforms.join(" + ")}`;
      state.games = state.games.filter((g) => g.id !== secondary.id);
      state.modal = { kind: "none" };
      await persistGames(state.games, state.catalogOrigin);
      updateWorkspaceRegions();
      pushToast(`Merged ${secondary.title} (${secondary.platform}) into ${primary.title}`);
      return;
    }

    if (form.id === "form-add-game") {
      const title = (document.getElementById("add-title") as HTMLInputElement).value.trim();
      const exe = (document.getElementById("add-exe") as HTMLInputElement).value.trim();
      const args = (document.getElementById("add-args") as HTMLInputElement).value.trim();
      if (!title || !exe) return;

      const lastSlash = Math.max(exe.lastIndexOf("\\"), exe.lastIndexOf("/"));
      const installDir = lastSlash > 0 ? exe.slice(0, lastSlash) : "";
      const newEntry: GameEntry = {
        id: `ext-${Date.now()}`,
        title,
        platform: "EXT",
        sourceLabel: "Standalone Binary",
        playtimeHours: 0,
        avgFps: null,
        lastPlayedIso: null,
        installed: true,
        favorite: false,
        hidden: false,
        blacklisted: false,
        executable: exe,
        launchArgs: args,
        installDir,
        coverPalette: ["#1b1615", "#2f2220", "#b86b5e"],
        coverMotif: "topo",
      };
      state.games.unshift(newEntry);
      if (state.catalogOrigin === "empty") {
        state.catalogOrigin = isTauriRuntime() ? "sqlite" : "demo";
      }
      state.activeFilter = "all";
      state.selectedGameId = newEntry.id;
      state.modal = { kind: "none" };
      syncInspectorDraftWithSelection();
      await persistGames(state.games, state.catalogOrigin);
      updateWorkspaceRegions();
      void hydrateCovers();
      pushToast(`Added ${title}`);
    }
  });

  window.addEventListener("keydown", (ev) => {
    const activeEl = document.activeElement as HTMLElement | null;
    const isInputFocused = Boolean(
      activeEl &&
        (activeEl.tagName === "INPUT" ||
          activeEl.tagName === "TEXTAREA" ||
          activeEl.tagName === "SELECT")
    );

    if (ev.key === "F11") {
      ev.preventDefault();
      void setConsoleMode(!state.consoleMode);
      return;
    }

    if (ev.key === "Escape") {
      if (state.contextMenu) {
        closeContextMenu();
        return;
      }
      if (state.modal.kind !== "none") {
        state.modal = { kind: "none" };
        renderModal();
        return;
      }
      if (state.moreMenuOpen) {
        state.moreMenuOpen = false;
        renderInspector();
        return;
      }
      if (state.consoleMode) {
        ev.preventDefault();
        void setConsoleMode(false);
        return;
      }
      if (state.sidebarDrawerOpen || state.inspectorDrawerOpen) {
        state.sidebarDrawerOpen = false;
        state.inspectorDrawerOpen = false;
        updateWorkspaceRegions();
        return;
      }
      if (activeEl?.id === "global-search") {
        if (state.searchQuery) {
          state.searchQuery = "";
          updateWorkspaceRegions();
        }
        searchInput?.blur();
        return;
      }
    }

    if (
      state.consoleMode &&
      !isInputFocused &&
      state.modal.kind === "none" &&
      (ev.key === "[" || ev.key === "]" || ev.key === "PageUp" || ev.key === "PageDown")
    ) {
      ev.preventDefault();
      cycleCategoryFilter(ev.key === "[" || ev.key === "PageUp" ? -1 : 1);
      return;
    }

    if (
      state.consoleMode &&
      !isInputFocused &&
      state.modal.kind === "none" &&
      ev.key.toLowerCase() === "f" &&
      !ev.ctrlKey &&
      !ev.metaKey
    ) {
      ev.preventDefault();
      void toggleSelectedGameFavorite();
      return;
    }

    if (
      (ev.ctrlKey || ev.metaKey) &&
      ev.key.toLowerCase() === "f" &&
      state.modal.kind === "none" &&
      !state.consoleMode
    ) {
      ev.preventDefault();
      closeContextMenu();
      searchInput?.focus();
      searchInput?.select();
      return;
    }

    if (ev.key === "/" && !isInputFocused && state.modal.kind === "none" && !state.consoleMode) {
      ev.preventDefault();
      closeContextMenu();
      searchInput?.focus();
      searchInput?.select();
      return;
    }

    if (
      !isInputFocused &&
      state.modal.kind === "none" &&
      (ev.key === "ArrowRight" ||
        ev.key === "ArrowLeft" ||
        ev.key === "ArrowDown" ||
        ev.key === "ArrowUp")
    ) {
      ev.preventDefault();
      const dir: GamepadDirection =
        ev.key === "ArrowRight"
          ? "right"
          : ev.key === "ArrowLeft"
            ? "left"
            : ev.key === "ArrowDown"
              ? "down"
              : "up";
      const hadItemFocus = Boolean(activeEl?.closest("[data-game-id]"));
      moveGameSelection(dir, hadItemFocus);
      return;
    }

    const itemTarget = activeEl?.closest("[data-game-id]") as HTMLElement | null;
    if (itemTarget && ev.key === " " && !isInputFocused && state.modal.kind === "none") {
      ev.preventDefault();
      const gid = itemTarget.dataset.gameId;
      if (gid) selectGame(gid, true);
      return;
    }

    const isStandaloneButtonOrLink = Boolean(
      activeEl &&
        (activeEl.tagName === "BUTTON" || activeEl.tagName === "A") &&
        !activeEl.hasAttribute("data-game-id")
    );
    if (
      ev.key === "Enter" &&
      !isInputFocused &&
      !isStandaloneButtonOrLink &&
      state.modal.kind === "none" &&
      !state.contextMenu &&
      state.selectedGameId
    ) {
      ev.preventDefault();
      if (itemTarget?.dataset.gameId && itemTarget.dataset.gameId !== state.selectedGameId) {
        selectGame(itemTarget.dataset.gameId, false);
      }
      void triggerPlayWithConsolePulse();
    }
  });
}

async function bootstrap(): Promise<void> {
  document.title = "ZetLauncher";
  installCoverImageHandlers();
  const app = document.getElementById("app");
  if (!app) return;

  app.innerHTML = buildShellMarkup();
  attachDelegatedEvents();
  updateWorkspaceRegions();

  // Live clock tick inside Console Mode
  window.setInterval(() => {
    if (!state.consoleMode) {
    clearConsoleHeroRotationTimer();
    activeConsoleFocusedGameId = null;
    return;
  }
    const clockEl = document.getElementById("console-clock");
    if (clockEl) clockEl.textContent = formatClockNow();
  }, 15000);

  // Native HTML5 Gamepad API controller integration (DualShock 4 / DualSense / Xbox / DS4Windows)
  installGamepadController({
    onMove: (dir) => {
      if (state.modal.kind !== "none") return;
      moveGameSelection(dir, false);
    },
    onConfirm: () => {
      if (state.contextMenu) {
        closeContextMenu();
        return;
      }
      if (state.modal.kind !== "none") return;
      if (state.selectedGameId) {
        void triggerPlayWithConsolePulse();
      }
    },
    onBack: () => {
      if (state.contextMenu) {
        closeContextMenu();
        return;
      }
      if (state.modal.kind !== "none") {
        state.modal = { kind: "none" };
        renderModal();
        return;
      }
      if (state.moreMenuOpen) {
        state.moreMenuOpen = false;
        renderInspector();
        return;
      }
      if (state.consoleMode) {
        void setConsoleMode(false);
      }
    },
    onFavorite: () => {
      if (state.modal.kind !== "none" || state.contextMenu) return;
      void toggleSelectedGameFavorite();
    },
    onPrevFilter: () => {
      if (state.modal.kind !== "none") return;
      cycleCategoryFilter(-1);
    },
    onNextFilter: () => {
      if (state.modal.kind !== "none") return;
      cycleCategoryFilter(1);
    },
    onConnectionChange: (connected, controllerId) => {
      const becameConnected = connected && !state.controllerConnected;
      state.controllerConnected = connected;
      state.controllerName = controllerId;
      if (becameConnected) {
        pushToast("Controller connected");
      }
      renderConsoleOverlay(getVisibleGames());
    },
  });

  state.customCssInfo = await loadOptionalCustomCss();

  if (isTauriRuntime()) {
    try {
      const [syncSettings, backupSettings] = await Promise.all([
        getSyncSettings(),
        getBackupSettings(),
      ]);
      state.syncSettings = syncSettings;
      state.backupSettings = backupSettings;
      const res = await syncAll();
      if (res) {
        state.games = res.games;
        state.lastSyncReport = res.report;
        state.catalogOrigin = "sqlite";
        state.amdSyncLabel = res.report.amdStatusLabel;
      }
    } catch (err) {
      state.syncError = `Failed loading SQLite library: ${String(err)}`;
    } finally {
      state.isSyncing = false;
      updateWorkspaceRegions();
      void wireGameEvents();
      void hydrateCovers();
    }
  }
}

void bootstrap();
