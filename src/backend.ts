import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import type {
  BackupSettings,
  CoverMotif,
  CustomCssInfo,
  DiscordBackupResult,
  ExportSyncResult,
  GameEntry,
  ImportSyncSummary,
  PlatformCode,
  SyncReport,
  SyncResponse,
  SyncSettings,
} from "./types";

const LOCAL_CUSTOM_CSS_KEY = "zetlauncher.customCss.v1";

interface RawStoredGame {
  id: string;
  title: string;
  platform: string;
  sourceLabel: string;
  playtimeHours: number;
  avgFps: number | null;
  lastPlayedIso: string | null;
  installed: boolean;
  favorite: boolean;
  hidden: boolean;
  blacklisted: boolean;
  executable: string;
  launchArgs: string;
  installDir: string;
  coverPalette: [string, string, string];
  coverMotif: string;
  customCoverUrl?: string | null;
  heroPath?: string | null;
  heroPaths?: string[] | null;
  mergedPlatforms?: string[] | null;
  steamPlaytimeMin?: number;
  amdPlaytimeMin?: number;
  localPlaytimeMin?: number;
  amdAvgFps?: number | null;
}

interface RawSyncResponse {
  games: RawStoredGame[];
  report: SyncReport;
}

const VALID_MOTIFS: Set<CoverMotif> = new Set([
  "topo",
  "arch",
  "strata",
  "horizon",
  "radial",
  "monolith",
]);

export function normalizePlatform(code: string): PlatformCode {
  const clean = code.trim().toLowerCase();
  if (clean === "epc" || clean === "epic") return "EPC";
  if (clean === "ext" || clean === "non_steam" || clean === "non-steam") return "EXT";
  return "STM";
}

export function effectivePlaytimeHours(game: {
  platform: PlatformCode;
  playtimeHours: number;
  steamPlaytimeMin?: number;
  amdPlaytimeMin?: number;
  localPlaytimeMin?: number;
}): number {
  const stmMin = game.steamPlaytimeMin ?? 0;
  const amdMin = game.amdPlaytimeMin ?? 0;
  const locMin = game.localPlaytimeMin ?? 0;
  const priorityMin =
    game.platform === "STM" ? Math.max(stmMin, locMin) : Math.max(amdMin, locMin);

  if (priorityMin > 0) {
    return priorityMin / 60;
  }
  return Number.isFinite(game.playtimeHours) ? Math.max(0, game.playtimeHours) : 0;
}

function mapStoredGame(raw: RawStoredGame): GameEntry {
  const motif: CoverMotif = VALID_MOTIFS.has(raw.coverMotif as CoverMotif)
    ? (raw.coverMotif as CoverMotif)
    : "topo";
  const platform = normalizePlatform(raw.platform);
  const steamPlaytimeMin = raw.steamPlaytimeMin ?? 0;
  const amdPlaytimeMin = raw.amdPlaytimeMin ?? 0;
  const localPlaytimeMin = raw.localPlaytimeMin ?? 0;
  const amdAvgFps = typeof raw.amdAvgFps === "number" ? raw.amdAvgFps : null;
  const avgFps = amdAvgFps ?? (typeof raw.avgFps === "number" ? raw.avgFps : null);
  const heroPaths = Array.isArray(raw.heroPaths)
    ? raw.heroPaths.map((p) => p.trim()).filter(Boolean)
    : raw.heroPath?.trim()
      ? [raw.heroPath.trim()]
      : undefined;
  const heroPath = heroPaths?.[0] ?? (raw.heroPath?.trim() || undefined);

  return {
    id: raw.id,
    title: raw.title,
    platform,
    sourceLabel: raw.sourceLabel,
    playtimeHours: effectivePlaytimeHours({
      platform,
      playtimeHours: raw.playtimeHours,
      steamPlaytimeMin,
      amdPlaytimeMin,
      localPlaytimeMin,
    }),
    avgFps,
    lastPlayedIso: raw.lastPlayedIso ?? null,
    installed: Boolean(raw.installed),
    favorite: Boolean(raw.favorite),
    hidden: Boolean(raw.hidden),
    blacklisted: Boolean(raw.blacklisted),
    executable: raw.executable,
    launchArgs: raw.launchArgs ?? "",
    installDir: raw.installDir ?? "",
    coverPalette: raw.coverPalette ?? ["#161b20", "#24303c", "#6c8ea8"],
    coverMotif: motif,
    customCoverUrl: raw.customCoverUrl ?? undefined,
    heroPath,
    heroPaths: heroPaths && heroPaths.length > 0 ? heroPaths : undefined,
    mergedPlatforms: raw.mergedPlatforms
      ? raw.mergedPlatforms.map(normalizePlatform)
      : undefined,
    steamPlaytimeMin,
    amdPlaytimeMin,
    localPlaytimeMin,
    amdAvgFps,
  };
}

function mapSyncResponse(res: RawSyncResponse): SyncResponse {
  return {
    games: res.games.map(mapStoredGame),
    report: res.report,
  };
}

export function isTauriRuntime(): boolean {
  return typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;
}

export async function syncSteam(): Promise<SyncResponse | null> {
  if (!isTauriRuntime()) return null;
  const res = await invoke<RawSyncResponse>("sync_steam");
  return mapSyncResponse(res);
}

export async function syncEpic(): Promise<SyncResponse | null> {
  if (!isTauriRuntime()) return null;
  const res = await invoke<RawSyncResponse>("sync_epic");
  return mapSyncResponse(res);
}

export async function syncAmd(): Promise<SyncResponse | null> {
  if (!isTauriRuntime()) return null;
  const res = await invoke<RawSyncResponse>("sync_amd");
  return mapSyncResponse(res);
}

export async function syncAll(): Promise<SyncResponse | null> {
  if (!isTauriRuntime()) return null;
  const res = await invoke<RawSyncResponse>("sync_all");
  return mapSyncResponse(res);
}

export async function loadDesktopLibraryFromSqlite(): Promise<GameEntry[]> {
  if (!isTauriRuntime()) return [];
  const rows = await invoke<RawStoredGame[]>("load_library_db");
  return rows.map(mapStoredGame);
}

export async function syncDesktopLibraryInSqlite(): Promise<GameEntry[]> {
  if (!isTauriRuntime()) return [];
  const rows = await invoke<RawStoredGame[]>("sync_library_db");
  return rows.map(mapStoredGame);
}

export async function saveDesktopLibraryToSqlite(games: GameEntry[]): Promise<void> {
  if (!isTauriRuntime()) return;
  await invoke("save_library_db", { games });
}

export async function getSyncSettings(): Promise<SyncSettings> {
  if (!isTauriRuntime()) {
    return { steamApiKey: "", steamId64: "", amdGmdbPath: "" };
  }
  return invoke<SyncSettings>("get_sync_settings");
}

export async function saveSyncSettings(settings: SyncSettings): Promise<void> {
  if (!isTauriRuntime()) return;
  await invoke("save_sync_settings", { settings });
}

const LOCAL_BACKUP_SETTINGS_KEY = "zetlauncher.backupSettings.v1";

export async function getBackupSettings(): Promise<BackupSettings> {
  if (!isTauriRuntime()) {
    try {
      const raw = localStorage.getItem(LOCAL_BACKUP_SETTINGS_KEY);
      if (raw) {
        const parsed = JSON.parse(raw) as Partial<BackupSettings>;
        return {
          discordWebhookUrl: parsed.discordWebhookUrl ?? "",
          autoBackupDiscord: Boolean(parsed.autoBackupDiscord),
          lastSyncStatus: parsed.lastSyncStatus ?? "",
        };
      }
    } catch {
      // Ignore malformed preview storage.
    }
    return { discordWebhookUrl: "", autoBackupDiscord: false, lastSyncStatus: "" };
  }
  return invoke<BackupSettings>("get_backup_settings");
}

export async function saveBackupSettings(
  discordWebhookUrl: string,
  autoBackupDiscord: boolean
): Promise<BackupSettings> {
  const cleanUrl = discordWebhookUrl.trim();
  if (!isTauriRuntime()) {
    if (
      cleanUrl &&
      !cleanUrl.startsWith("https://discord.com/api/webhooks/") &&
      !cleanUrl.startsWith("https://discordapp.com/api/webhooks/")
    ) {
      throw new Error(
        "Invalid Discord webhook URL. Only https://discord.com/api/webhooks/... or https://discordapp.com/api/webhooks/... URLs are accepted."
      );
    }
    if (!cleanUrl && autoBackupDiscord) {
      throw new Error("Enter a valid Discord webhook URL before enabling auto-backup on exit.");
    }
    const prev = await getBackupSettings();
    const next: BackupSettings = {
      discordWebhookUrl: cleanUrl,
      autoBackupDiscord,
      lastSyncStatus: prev.lastSyncStatus,
    };
    localStorage.setItem(LOCAL_BACKUP_SETTINGS_KEY, JSON.stringify(next));
    return next;
  }
  return invoke<BackupSettings>("save_backup_settings", {
    discordWebhookUrl: cleanUrl,
    autoBackupDiscord,
  });
}

export async function exportSyncJson(demoGames?: GameEntry[]): Promise<ExportSyncResult | null> {
  if (isTauriRuntime()) {
    return invoke<ExportSyncResult | null>("export_sync_json", { targetPath: null });
  }
  const list = (demoGames ?? []).filter((g) => !g.blacklisted);
  const nowIso = new Date().toISOString().replace(/\.\d{3}Z$/, "Z");
  const payload = {
    version: 1,
    app: "ZetLauncher",
    updated_at: nowIso,
    games: list.map((g) => ({
      title: g.title,
      platform: g.platform === "EPC" ? "epic" : g.platform === "EXT" ? "non_steam" : "steam",
      ...(g.platform === "STM" && g.id.startsWith("stm-")
        ? { steam_app_id: g.id.slice(4) }
        : {}),
      playtime_mins: Math.round(effectivePlaytimeHours(g) * 60),
      avg_fps: g.avgFps,
      total_sessions: 0,
      last_played: g.lastPlayedIso,
      is_favorite: g.favorite,
      is_hidden: g.hidden,
    })),
  };
  const blob = new Blob([JSON.stringify(payload, null, 2)], { type: "application/json" });
  const a = document.createElement("a");
  a.href = URL.createObjectURL(blob);
  a.download = "zetlauncher-sync.json";
  a.click();
  URL.revokeObjectURL(a.href);
  const human = `${nowIso.slice(0, 10)} ${nowIso.slice(11, 16)} UTC`;
  const statusText = `Exported ${list.length} ${list.length === 1 ? "game" : "games"} · ${human}`;
  return {
    path: "zetlauncher-sync.json",
    gamesCount: list.length,
    timestamp: nowIso,
    statusText,
  };
}

export async function importSyncJson(): Promise<{
  summary: ImportSyncSummary;
  games: GameEntry[];
} | null> {
  if (!isTauriRuntime()) {
    throw new Error("Import Sync JSON requires the ZetLauncher Tauri desktop runtime.");
  }
  const res = await invoke<{
    summary: ImportSyncSummary;
    games: RawStoredGame[];
  } | null>("import_sync_json", { sourcePath: null });
  if (!res) return null;
  return {
    summary: res.summary,
    games: res.games.map(mapStoredGame),
  };
}

export async function sendDiscordBackup(): Promise<DiscordBackupResult> {
  if (!isTauriRuntime()) {
    throw new Error("Discord webhook upload requires the ZetLauncher Tauri desktop runtime.");
  }
  return invoke<DiscordBackupResult>("send_discord_backup");
}

export function applyCustomCssToDom(cssText: string, sourceLabel?: string): void {
  let styleEl = document.getElementById("zet-custom-css") as HTMLStyleElement | null;
  if (!styleEl) {
    styleEl = document.createElement("style");
    styleEl.id = "zet-custom-css";
    document.head.appendChild(styleEl);
  }
  if (sourceLabel) {
    styleEl.dataset.source = sourceLabel;
  }
  styleEl.textContent = cssText;
}

export async function loadOptionalCustomCss(): Promise<CustomCssInfo> {
  if (isTauriRuntime()) {
    try {
      const payload = await invoke<CustomCssInfo>("load_custom_css");
      applyCustomCssToDom(payload.css, payload.customCssPath);
      return payload;
    } catch {
      // Fall through to local fallback if command unavailable.
    }
  }

  let stored = localStorage.getItem(LOCAL_CUSTOM_CSS_KEY) ?? "";
  if (!stored) {
    try {
      const resp = await fetch("/custom.css", { cache: "no-store" });
      if (resp.ok) {
        const contentType = resp.headers.get("content-type") ?? "";
        if (contentType.includes("text/css") || !contentType.includes("text/html")) {
          stored = await resp.text();
        }
      }
    } catch {
      // Optional file not present in dev root.
    }
  }

  applyCustomCssToDom(stored, "%APPDATA%\\com.zetlauncher.desktop\\custom.css");
  return {
    configDir: "%APPDATA%\\com.zetlauncher.desktop",
    customCssPath: "%APPDATA%\\com.zetlauncher.desktop\\custom.css",
    exists: stored.trim().length > 0,
    css: stored,
  };
}

export async function saveLocalCustomCss(cssText: string): Promise<CustomCssInfo> {
  localStorage.setItem(LOCAL_CUSTOM_CSS_KEY, cssText);
  applyCustomCssToDom(cssText, "custom.css (active override)");
  if (isTauriRuntime()) {
    try {
      await invoke<CustomCssInfo>("create_starter_custom_css");
    } catch {
      // Keep in-memory override active even if disk write fails.
    }
  }
  return {
    configDir: "%APPDATA%\\com.zetlauncher.desktop",
    customCssPath: "%APPDATA%\\com.zetlauncher.desktop\\custom.css",
    exists: cssText.trim().length > 0,
    css: cssText,
  };
}

export async function createStarterCustomCssFile(): Promise<CustomCssInfo> {
  if (isTauriRuntime()) {
    const payload = await invoke<CustomCssInfo>("create_starter_custom_css");
    applyCustomCssToDom(payload.css, payload.customCssPath);
    return payload;
  }
  const starter = `/* ZetLauncher custom.css override (loaded after src/styles.css) */\n:root {\n  /* --bg-window: #121316; */\n}`;
  return saveLocalCustomCss(starter);
}

export async function minimizeAppWindow(): Promise<boolean> {
  if (!isTauriRuntime()) return false;
  await getCurrentWindow().minimize();
  return true;
}

export async function toggleMaximizeAppWindow(): Promise<boolean> {
  if (!isTauriRuntime()) return false;
  await getCurrentWindow().toggleMaximize();
  return true;
}

export async function closeAppWindow(): Promise<boolean> {
  if (!isTauriRuntime()) return false;
  await getCurrentWindow().close();
  return true;
}

export async function setAppFullscreen(fullscreen: boolean): Promise<boolean> {
  if (isTauriRuntime()) {
    try {
      await getCurrentWindow().setFullscreen(fullscreen);
      return true;
    } catch {
      return false;
    }
  }
  if (typeof document !== "undefined") {
    try {
      if (fullscreen && !document.fullscreenElement) {
        await document.documentElement.requestFullscreen();
      } else if (!fullscreen && document.fullscreenElement) {
        await document.exitFullscreen();
      }
      return true;
    } catch {
      return false;
    }
  }
  return false;
}

export async function openFolderTarget(pathStr: string): Promise<{ ok: boolean; message: string }> {
  if (isTauriRuntime()) {
    try {
      await invoke("open_folder_in_shell", { targetPath: pathStr });
      return { ok: true, message: `Opened folder: ${pathStr}` };
    } catch (err) {
      return { ok: false, message: String(err) };
    }
  }

  if (navigator.clipboard) {
    try {
      await navigator.clipboard.writeText(pathStr);
      return { ok: true, message: `Copied install path to clipboard: ${pathStr}` };
    } catch {
      // Ignore clipboard restriction in headless browser.
    }
  }
  return { ok: true, message: `Install path: ${pathStr}` };
}

export interface RunningGame {
  id: string;
  title: string;
}

export interface SessionEnded {
  id: string;
  title: string;
  minutes: number;
  localPlaytimeMin: number;
  lastPlayedIso: string;
}

export async function launchGameProcess(
  gameId: string,
  executable: string,
  launchArgs: string
): Promise<{ ok: boolean; message: string }> {
  if (isTauriRuntime()) {
    try {
      const running = await invoke<RunningGame>("launch_game", { id: gameId });
      return { ok: true, message: `Launched ${running.title}` };
    } catch (err) {
      return { ok: false, message: String(err) };
    }
  }

  if (!executable.trim()) {
    return { ok: false, message: "Executable path is empty. Set a valid binary or store URI first." };
  }
  return { ok: true, message: `Launched ${executable}${launchArgs ? ` ${launchArgs}` : ""}` };
}

export async function stopGameProcess(): Promise<{ ok: boolean; message: string }> {
  if (!isTauriRuntime()) return { ok: true, message: "Stopped" };
  try {
    await invoke("stop_game");
    return { ok: true, message: "Stop requested" };
  } catch (err) {
    return { ok: false, message: String(err) };
  }
}

export async function getRunningGame(): Promise<RunningGame | null> {
  if (!isTauriRuntime()) return null;
  return invoke<RunningGame | null>("get_running_game");
}

export async function openGameDir(id: string): Promise<{ ok: boolean; message: string }> {
  if (!isTauriRuntime()) return { ok: false, message: "Open folder requires the desktop app." };
  try {
    await invoke("open_game_dir", { id });
    return { ok: true, message: "Opened game folder" };
  } catch (err) {
    return { ok: false, message: String(err) };
  }
}

export async function setGameCover(id: string, path: string): Promise<string> {
  return invoke<string>("set_game_cover", { id, path });
}

export async function pickCustomCover(id: string): Promise<string | null> {
  if (!isTauriRuntime()) {
    throw new Error("Native cover file picker requires the ZetLauncher desktop app.");
  }
  return invoke<string | null>("pick_custom_cover", { id });
}

export async function resetCustomCover(id: string): Promise<string | null> {
  if (!isTauriRuntime()) return null;
  return invoke<string | null>("reset_custom_cover", { id });
}

export async function ensureGameCover(id: string): Promise<string | null> {
  if (!isTauriRuntime()) return null;
  try {
    return await invoke<string | null>("ensure_game_cover", { id });
  } catch {
    return null; // keep the geometric SVG plate
  }
}

export async function fetchHeroBackdrop(id: string): Promise<string[]> {
  if (!isTauriRuntime()) return [];
  try {
    const res = await invoke<string[] | string | null>("fetch_hero_backdrop", { id });
    if (Array.isArray(res)) {
      return res.map((p) => p.trim()).filter(Boolean);
    }
    if (typeof res === "string" && res.trim()) {
      return [res.trim()];
    }
    return [];
  } catch {
    return [];
  }
}

export async function subscribeGameEvents(handlers: {
  onRunningChanged: (game: RunningGame | null) => void;
  onSessionEnded: (ended: SessionEnded) => void;
}): Promise<void> {
  if (!isTauriRuntime()) return;
  await listen<RunningGame | null>("game-running-changed", (e) =>
    handlers.onRunningChanged(e.payload ?? null)
  );
  await listen<SessionEnded>("game-session-ended", (e) => handlers.onSessionEnded(e.payload));
}
