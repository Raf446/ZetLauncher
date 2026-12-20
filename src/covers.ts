import { convertFileSrc } from "@tauri-apps/api/core";
import type { CoverMotif, GameEntry } from "./types";

const coverCache = new Map<string, string>();
const landscapeCoverUrls = new Set<string>();

let handlersInstalled = false;

function recordCoverOrientation(url: string, isLandscape: boolean): void {
  if (!url) return;
  if (isLandscape) {
    landscapeCoverUrls.add(url);
  } else {
    landscapeCoverUrls.delete(url);
  }
}

export function isLandscapeCoverUrl(url: string): boolean {
  return landscapeCoverUrls.has(url);
}

export function installCoverImageHandlers(): void {
  if (handlersInstalled || typeof document === "undefined") return;
  handlersInstalled = true;

  // Any cover image that fails to load (404, deleted cache file) swaps to the geometric SVG plate.
  document.addEventListener(
    "error",
    (ev) => {
      const img = ev.target;
      if (!(img instanceof HTMLImageElement)) return;
      const fallback = img.dataset.fallback;
      if (!fallback) return;
      delete img.dataset.fallback;
      img.src = fallback;
    },
    true
  );

  // Detect landscape grid covers (naturalWidth > naturalHeight, e.g. Steam header.jpg)
  // and enable the two-layer blurred backdrop + centered object-contain foreground inside 2:3 cards.
  document.addEventListener(
    "load",
    (ev) => {
      const img = ev.target;
      if (!(img instanceof HTMLImageElement)) return;
      const isDesktopPoster = img.classList.contains("poster-art");
      const isConsoleTile = img.classList.contains("console-tile-img");
      if (!isDesktopPoster && !isConsoleTile) return;
      if (img.naturalWidth <= 0 || img.naturalHeight <= 0) return;

      const landscape = img.naturalWidth > img.naturalHeight;
      const rawSrc = img.getAttribute("src") ?? "";
      const resolvedSrc = img.currentSrc || rawSrc;
      recordCoverOrientation(rawSrc, landscape);
      if (resolvedSrc && resolvedSrc !== rawSrc) {
        recordCoverOrientation(resolvedSrc, landscape);
      }

      if (isDesktopPoster) {
        const wrap = img.closest(".poster-art-wrap");
        if (!wrap) return;
        const bg = wrap.querySelector(".poster-art-bg") as HTMLImageElement | null;
        if (bg && landscape && resolvedSrc && bg.getAttribute("src") !== resolvedSrc) {
          bg.src = resolvedSrc;
        }
        wrap.classList.toggle("is-landscape", landscape);
      } else {
        const tile = img.closest(".console-tile");
        if (!tile) return;
        const bg = tile.querySelector(".console-tile-bg") as HTMLImageElement | null;
        if (bg && landscape && resolvedSrc && bg.getAttribute("src") !== resolvedSrc) {
          bg.src = resolvedSrc;
        }
        tile.classList.toggle("is-landscape", landscape);
      }
    },
    true
  );
}

function renderMotif(motif: CoverMotif, accent: string, mid: string): string {
  switch (motif) {
    case "topo":
      return `
        <path d="M-20 235 C 95 180, 305 310, 420 235" fill="none" stroke="${accent}" stroke-opacity="0.34" stroke-width="1.8"/>
        <path d="M-20 295 C 95 240, 305 370, 420 295" fill="none" stroke="${accent}" stroke-opacity="0.46" stroke-width="2"/>
        <path d="M-20 355 C 95 300, 305 430, 420 355" fill="none" stroke="${mid}" stroke-opacity="0.65" stroke-width="1.6"/>
        <circle cx="200" cy="295" r="76" fill="${mid}" fill-opacity="0.32" stroke="${accent}" stroke-opacity="0.44" stroke-width="1.8"/>
        <circle cx="200" cy="295" r="32" fill="${accent}" fill-opacity="0.22" stroke="${accent}" stroke-opacity="0.52" stroke-width="1.5"/>
      `;
    case "arch":
      return `
        <rect x="86" y="114" width="228" height="372" rx="114" fill="none" stroke="${accent}" stroke-opacity="0.42" stroke-width="2"/>
        <rect x="122" y="156" width="156" height="288" rx="78" fill="${mid}" fill-opacity="0.42" stroke="${accent}" stroke-opacity="0.28" stroke-width="1.4"/>
        <circle cx="200" cy="300" r="34" fill="${accent}" fill-opacity="0.22"/>
        <line x1="200" y1="88" x2="200" y2="512" stroke="${accent}" stroke-opacity="0.26" stroke-width="1.4"/>
      `;
    case "strata":
      return `
        <polygon points="0,350 400,245 400,600 0,600" fill="${mid}" fill-opacity="0.54"/>
        <polygon points="0,430 400,335 400,600 0,600" fill="${accent}" fill-opacity="0.24"/>
        <circle cx="200" cy="240" r="56" fill="${accent}" fill-opacity="0.2" stroke="${accent}" stroke-opacity="0.44" stroke-width="1.8"/>
        <line x1="72" y1="240" x2="328" y2="240" stroke="${accent}" stroke-opacity="0.34" stroke-width="1.6"/>
      `;
    case "horizon":
      return `
        <circle cx="200" cy="276" r="96" fill="${accent}" fill-opacity="0.26" stroke="${accent}" stroke-opacity="0.4" stroke-width="1.6"/>
        <rect x="0" y="306" width="400" height="294" fill="${mid}" fill-opacity="0.64"/>
        <line x1="44" y1="306" x2="356" y2="306" stroke="${accent}" stroke-opacity="0.54" stroke-width="2"/>
      `;
    case "radial":
      return `
        <circle cx="200" cy="300" r="132" fill="none" stroke="${accent}" stroke-opacity="0.32" stroke-width="1.8"/>
        <circle cx="200" cy="300" r="86" fill="${mid}" fill-opacity="0.34" stroke="${accent}" stroke-opacity="0.38" stroke-width="1.6"/>
        <circle cx="200" cy="300" r="36" fill="${accent}" fill-opacity="0.32"/>
        <line x1="56" y1="300" x2="344" y2="300" stroke="${accent}" stroke-opacity="0.3" stroke-width="1.4"/>
      `;
    case "monolith":
      return `
        <rect x="132" y="124" width="136" height="352" rx="8" fill="${mid}" fill-opacity="0.6" stroke="${accent}" stroke-opacity="0.46" stroke-width="1.8"/>
        <rect x="164" y="168" width="72" height="264" rx="4" fill="${accent}" fill-opacity="0.2" stroke="${accent}" stroke-opacity="0.3" stroke-width="1.2"/>
      `;
  }
}

// Generates pure geometric 2:3 poster artwork with no low-contrast SVG text or duplicated caption titles.
export function getFallbackCoverUrl(game: GameEntry): string {
  return buildPlateUrl(game);
}

function withCacheBust(url: string, bust?: number): string {
  if (!bust || url.startsWith("data:")) return url;
  const sep = url.includes("?") ? "&" : "?";
  return `${url}${sep}v=${bust}`;
}

export function getCoverUrl(game: GameEntry): string {
  const custom = game.customCoverUrl?.trim();
  if (custom) {
    const base = /^(https?:|data:)/i.test(custom) ? custom : convertFileSrc(custom);
    return withCacheBust(base, game.coverCacheBust);
  }
  if (game.cachedCoverPath) {
    return withCacheBust(convertFileSrc(game.cachedCoverPath), game.coverCacheBust);
  }

  return buildPlateUrl(game);
}

/** Resolves all dedicated widescreen Console Mode hero backdrops (`hero_<game_id>_0..3.<ext>`), if cached. */
export function getHeroBackdropUrls(game: GameEntry): string[] {
  const rawList =
    game.heroPaths && game.heroPaths.length > 0
      ? game.heroPaths
      : game.heroPath?.trim()
        ? [game.heroPath.trim()]
        : [];
  const seen = new Set<string>();
  const urls: string[] = [];
  for (const item of rawList) {
    const trimmed = item.trim();
    if (!trimmed || seen.has(trimmed)) continue;
    seen.add(trimmed);
    urls.push(/^(https?:|data:)/i.test(trimmed) ? trimmed : convertFileSrc(trimmed));
  }
  return urls;
}

/** Resolves the primary widescreen Console Mode hero backdrop, if cached. */
export function getHeroBackdropUrl(game: GameEntry): string | null {
  return getHeroBackdropUrls(game)[0] ?? null;
}

function buildPlateUrl(game: GameEntry): string {
  const cacheKey = `${game.id}:${game.coverPalette.join(",")}:${game.coverMotif}`;
  const cached = coverCache.get(cacheKey);
  if (cached) {
    return cached;
  }

  const [base, mid, accent] = game.coverPalette;

  const svg = `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 400 600" width="400" height="600" preserveAspectRatio="xMidYMid slice">
    <defs>
      <linearGradient id="bg" x1="0.15" y1="0" x2="0.85" y2="1">
        <stop offset="0%" stop-color="${mid}"/>
        <stop offset="100%" stop-color="${base}"/>
      </linearGradient>
      <radialGradient id="glow" cx="50%" cy="48%" r="52%">
        <stop offset="0%" stop-color="${accent}" stop-opacity="0.22"/>
        <stop offset="100%" stop-color="${base}" stop-opacity="0"/>
      </radialGradient>
      <linearGradient id="fade" x1="0" y1="0.58" x2="0" y2="1">
        <stop offset="0%" stop-color="${base}" stop-opacity="0"/>
        <stop offset="100%" stop-color="#101115" stop-opacity="0.68"/>
      </linearGradient>
    </defs>
    <rect width="400" height="600" fill="url(#bg)"/>
    <rect width="400" height="600" fill="url(#glow)"/>
    ${renderMotif(game.coverMotif, accent, mid)}
    <rect x="24" y="24" width="352" height="552" rx="12" fill="none" stroke="${accent}" stroke-opacity="0.24" stroke-width="1.4"/>
    <line x1="168" y1="52" x2="232" y2="52" stroke="${accent}" stroke-opacity="0.36" stroke-width="1.6" stroke-linecap="round"/>
    <line x1="182" y1="548" x2="218" y2="548" stroke="${accent}" stroke-opacity="0.28" stroke-width="1.6" stroke-linecap="round"/>
    <rect width="400" height="600" fill="url(#fade)"/>
  </svg>`;

  const url = `data:image/svg+xml;utf8,${encodeURIComponent(svg)}`;
  coverCache.set(cacheKey, url);
  return url;
}
