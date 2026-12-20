export type PlatformCode = "STM" | "EPC" | "EXT";

export type FilterKey =
  | "all"
  | "favorites"
  | "installed"
  | "steam"
  | "epic"
  | "non-steam"
  | "hidden"
  | "duplicates"
  | "blacklist";

export type SortKey = "playtime" | "title" | "lastPlayed" | "avgFps" | "platform";

export type SortDir = "asc" | "desc";

export type ViewMode = "grid" | "list";

export type CoverMotif = "topo" | "arch" | "strata" | "horizon" | "radial" | "monolith";

export interface GameEntry {
  id: string;
  title: string;
  platform: PlatformCode;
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
  coverMotif: CoverMotif;
  customCoverUrl?: string;
  /** Primary local cached widescreen hero backdrop path for Console Mode. */
  heroPath?: string;
  /** All valid cached widescreen hero backdrop paths (`hero_<game_id>_0..3.<ext>`) on disk. */
  heroPaths?: string[];
  /** Local cached Steam poster path (not persisted to the DB). */
  cachedCoverPath?: string;
  /** Runtime cache-buster appended when a local cover is changed/reset. */
  coverCacheBust?: number;
  mergedPlatforms?: PlatformCode[];
  steamPlaytimeMin?: number;
  amdPlaytimeMin?: number;
  localPlaytimeMin?: number;
  amdAvgFps?: number | null;
}

export interface SyncSettings {
  steamApiKey: string;
  steamId64: string;
  amdGmdbPath: string;
  steamgriddbApiKey?: string;
}

export interface BackupSettings {
  discordWebhookUrl: string;
  autoBackupDiscord: boolean;
  lastSyncStatus: string;
}

export interface ExportSyncResult {
  path: string;
  gamesCount: number;
  timestamp: string;
  statusText: string;
}

export interface ImportSyncSummary {
  path: string;
  importedTotal: number;
  mergedCount: number;
  addedCount: number;
  timestamp: string;
  statusText: string;
}

export interface DiscordBackupResult {
  gamesCount: number;
  timestamp: string;
  statusText: string;
}

export interface SyncReport {
  steamOk: boolean;
  steamCount: number;
  steamPlaytimeUpdated: number;
  epicOk: boolean;
  epicCount: number;
  amdOk: boolean;
  amdMatched: number;
  amdInserted: number;
  amdBlacklisted: number;
  amdStatusLabel: string;
  warnings: string[];
  syncedAtHm: string;
}

export interface SyncResponse {
  games: GameEntry[];
  report: SyncReport;
}

export interface CustomCssInfo {
  configDir: string;
  customCssPath: string;
  exists: boolean;
  css: string;
}

export type ModalState =
  | { kind: "none" }
  | { kind: "settings" }
  | { kind: "edit-metadata"; gameId: string }
  | { kind: "merge"; gameId: string }
  | { kind: "add-game" };
