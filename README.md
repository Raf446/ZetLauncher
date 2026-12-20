<div align="center">
  <img src="src-tauri/icons/128x128@2x.png" alt="ZetLauncher logo" width="88" height="88" />
  <h1>ZetLauncher</h1>
  <p>A fast, lightweight Windows game launcher built with Tauri v2 and Rust, so you don't have to keep three storefronts running in the background.</p>
  <p>
    <img src="https://img.shields.io/badge/Tauri-v2-24C8DB?style=flat-square&logo=tauri&logoColor=white" alt="Tauri v2" />
    <img src="https://img.shields.io/badge/Rust-stable-DEA584?style=flat-square&logo=rust&logoColor=black" alt="Rust" />
    <img src="https://img.shields.io/badge/TypeScript-5.7-3178C6?style=flat-square&logo=typescript&logoColor=white" alt="TypeScript" />
    <img src="https://img.shields.io/badge/Windows-10%2F11-0078D4?style=flat-square&logo=windows" alt="Windows 10/11" />
    <a href="LICENSE"><img src="https://img.shields.io/badge/License-MIT-e5e7eb?style=flat-square" alt="MIT" /></a>
  </p>
</div>

<p align="center">
  <img src="assets/screenshots/console-mode.png" alt="ZetLauncher PS5-style fullscreen Console Mode with 16:9 widescreen hero backdrop" width="100%" />
</p>

## Desktop View

<p align="center">
  <img src="assets/screenshots/library-grid.png" alt="ZetLauncher desktop poster grid, sidebar filters, and game inspector" width="100%" />
</p>

<table>
  <tr>
    <td width="50%" valign="top">
      <img src="assets/screenshots/inspector.png" alt="Right Inspector showing playtime, average FPS, launch config, and Change Cover" width="100%" />
      <p align="center"><sub>Right Inspector: playtime, AMD average FPS, launch arguments, and local custom cover picker.</sub></p>
    </td>
    <td width="50%" valign="top">
      <img src="assets/screenshots/settings-backup.png" alt="Settings dialog scrolled to SteamGridDB key, JSON sync, and Discord webhook backup" width="100%" />
      <p align="center"><sub>Settings: local SteamGridDB key, portable JSON export/import, and optional Discord webhook backup.</sub></p>
    </td>
  </tr>
</table>

## PS5-Style Console Mode (`F11`)

Press `F11` (or click **Console** in the top bar) to switch from the 3-panel desktop layout into a fullscreen couch view with widescreen 16:9 hero art. DualShock 4, DualSense, Xbox, and DS4Windows controllers work out of the box via Windows XInput and WebView2.

| Controller | Keyboard | Action |
| :--- | :--- | :--- |
| `D-Pad` / `Left Stick` | `Arrow Keys` | Move across the game ribbon |
| `X` / `A` | `Enter` | Launch selected game |
| `△` / `Y` | `F` | Toggle Favorite |
| `L1` / `R1` | `[` / `]` or `PgUp` / `PgDn` | Cycle category filters (`Installed`, `Favorites`, `All Games`, `Steam`, `Epic`, `Non-Steam`) |
| `O` / `B` | `Esc` or `F11` | Exit Console Mode back to desktop view |

## What It Does

- Auto-scans installed Steam manifests (`appmanifest_*.acf` + `localconfig.vdf`), Epic Games `.item` manifests, and AMD Adrenalin's `gmdb.blb` database into a local SQLite library.
- Prioritizes Steam's playtime counter for Steam games, uses AMD telemetry for Epic and standalone binaries so hours aren't double-counted, tracks live sessions while you play, and calculates playtime-weighted Avg. FPS from `gmdb.blb`.
- Pulls `600×900` portrait covers from Steam (`IStoreBrowseService` capsules and CDNs) or SteamGridDB into `%APPDATA%\com.zetlauncher.desktop\covers\`, and lets you pick custom local `.png`, `.jpg`, or `.webp` covers per game.
- Caches up to 4 distinct static widescreen hero backdrops per game (Steam `library_hero.jpg` + SteamGridDB heroes), advancing on focus and auto-rotating every 9 seconds in Console Mode with a smooth crossfade.
- Exports and imports portable library metadata (`zetlauncher-sync.json`) with safe non-destructive merging, leaving local `.exe` paths, cached covers, and keys out of the file.
- Includes an opt-in Discord webhook backup so you can send `zetlauncher-sync.json` to a private server channel before reinstalling Windows.

## Optional Setup

Everything stays local on your PC in `%APPDATA%\com.zetlauncher.desktop\` by default. Auto-backup is OFF out of the box, and neither key below is needed to scan or launch games.

### SteamGridDB API Key
Grab a free key at [steamgriddb.com/profile/preferences/api](https://www.steamgriddb.com/profile/preferences/api), open **Settings**, and paste it into **SteamGridDB API Key**. The key stays strictly in your local SQLite database and fetches `600×900` posters plus rotating 16:9 Console Mode hero backdrops.

### Private Discord Webhook
Create a webhook in a private Discord server channel (*Edit Channel -> Integrations -> Webhooks*) and paste the URL under **Settings -> Backup & Sync**. Click **Send Backup Now** whenever you want a snapshot, or turn on **Auto-backup to Discord on exit** (OFF by default). Only `zetlauncher-sync.json` is uploaded; API keys, webhook URLs, and local file paths are never sent.

## Build It Yourself

### Prerequisites
- [Node.js](https://nodejs.org/) 20+ and npm
- [Rust](https://rustup.rs/) (stable Windows MSVC toolchain)
- Windows 10 or 11 with Microsoft Edge WebView2 Runtime (preinstalled on Windows 11 and current Windows 10)

```powershell
git clone https://github.com/Raf446/ZetLauncher.git
cd ZetLauncher
npm install

# Run in development mode
npm run tauri dev

# Build optimized Windows installers (.exe NSIS / .msi)
npm run tauri build
```

You can also edit `%APPDATA%\com.zetlauncher.desktop\custom.css` directly from **Settings** to tweak colors or fonts without recompiling.

## License

Released under the [MIT License](LICENSE).
