import type { CoverMotif, GameEntry } from "./types";

const coverCache = new Map<string, string>();

function renderMotif(motif: CoverMotif, accent: string, mid: string): string {
  switch (motif) {
    case "topo":
      return `
        <path d="M-20 210 C 90 155, 220 275, 420 185" fill="none" stroke="${accent}" stroke-opacity="0.38" stroke-width="2"/>
        <path d="M-20 275 C 110 220, 240 340, 420 245" fill="none" stroke="${accent}" stroke-opacity="0.28" stroke-width="1.6"/>
        <path d="M-20 340 C 130 285, 260 400, 420 305" fill="none" stroke="${mid}" stroke-opacity="0.52" stroke-width="1.5"/>
        <circle cx="256" cy="215" r="78" fill="none" stroke="${accent}" stroke-opacity="0.32" stroke-width="1.8"/>
      `;
    case "arch":
      return `
        <rect x="76" y="104" width="248" height="392" rx="124" fill="none" stroke="${accent}" stroke-opacity="0.38" stroke-width="2"/>
        <rect x="116" y="152" width="168" height="344" rx="84" fill="${mid}" fill-opacity="0.36"/>
        <line x1="200" y1="74" x2="200" y2="526" stroke="${accent}" stroke-opacity="0.24" stroke-width="1.4"/>
      `;
    case "strata":
      return `
        <polygon points="0,340 400,220 400,600 0,600" fill="${mid}" fill-opacity="0.52"/>
        <polygon points="0,425 400,320 400,600 0,600" fill="${accent}" fill-opacity="0.24"/>
        <line x1="56" y1="156" x2="344" y2="156" stroke="${accent}" stroke-opacity="0.34" stroke-width="2"/>
      `;
    case "horizon":
      return `
        <circle cx="200" cy="265" r="104" fill="${accent}" fill-opacity="0.25"/>
        <rect x="0" y="298" width="400" height="302" fill="${mid}" fill-opacity="0.62"/>
        <line x1="0" y1="298" x2="400" y2="298" stroke="${accent}" stroke-opacity="0.48" stroke-width="2"/>
      `;
    case "radial":
      return `
        <circle cx="200" cy="285" r="138" fill="none" stroke="${accent}" stroke-opacity="0.32" stroke-width="1.8"/>
        <circle cx="200" cy="285" r="90" fill="none" stroke="${accent}" stroke-opacity="0.26" stroke-width="1.5"/>
        <circle cx="200" cy="285" r="38" fill="${accent}" fill-opacity="0.3"/>
        <line x1="62" y1="285" x2="338" y2="285" stroke="${mid}" stroke-opacity="0.52" stroke-width="1.4"/>
      `;
    case "monolith":
      return `
        <rect x="132" y="118" width="136" height="356" fill="${mid}" fill-opacity="0.58" stroke="${accent}" stroke-opacity="0.42" stroke-width="1.8"/>
        <rect x="164" y="162" width="72" height="268" fill="${accent}" fill-opacity="0.18"/>
      `;
  }
}

// Generates pure geometric 2:3 poster artwork with no low-contrast SVG text or duplicated caption titles.
export function getCoverUrl(game: GameEntry): string {
  if (game.customCoverUrl && game.customCoverUrl.trim().length > 0) {
    return game.customCoverUrl.trim();
  }

  const cacheKey = `${game.id}:${game.coverPalette.join(",")}:${game.coverMotif}`;
  const cached = coverCache.get(cacheKey);
  if (cached) {
    return cached;
  }

  const [base, mid, accent] = game.coverPalette;

  const svg = `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 400 600" width="400" height="600">
    <defs>
      <linearGradient id="bg" x1="0" y1="0" x2="0.8" y2="1">
        <stop offset="0%" stop-color="${mid}"/>
        <stop offset="100%" stop-color="${base}"/>
      </linearGradient>
      <linearGradient id="fade" x1="0" y1="0.55" x2="0" y2="1">
        <stop offset="0%" stop-color="${base}" stop-opacity="0"/>
        <stop offset="100%" stop-color="#101115" stop-opacity="0.76"/>
      </linearGradient>
    </defs>
    <rect width="400" height="600" fill="url(#bg)"/>
    ${renderMotif(game.coverMotif, accent, mid)}
    <rect x="24" y="24" width="352" height="552" rx="12" fill="none" stroke="${accent}" stroke-opacity="0.16" stroke-width="1.2"/>
    <rect width="400" height="600" fill="url(#fade)"/>
  </svg>`;

  const url = `data:image/svg+xml;utf8,${encodeURIComponent(svg)}`;
  coverCache.set(cacheKey, url);
  return url;
}
