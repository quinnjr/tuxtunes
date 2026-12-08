<h1 align="center">TuxTunes</h1>

<p align="center">
  <strong>A desktop music library manager and player for Linux — an iTunes replacement that takes your iTunes library with you.</strong>
</p>

<p align="center">
  <a href="https://github.com/quinnjr/tuxtunes/actions/workflows/ci.yml"><img alt="CI" src="https://github.com/quinnjr/tuxtunes/actions/workflows/ci.yml/badge.svg"></a>
  <img alt="Platform" src="https://img.shields.io/badge/platform-Linux-informational">
  <img alt="Tauri" src="https://img.shields.io/badge/Tauri-2.x-24C8DB">
  <img alt="Angular" src="https://img.shields.io/badge/Angular-22-DD0031">
  <img alt="Rust" src="https://img.shields.io/badge/Rust-2024-000000">
  <img alt="License" src="https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue">
</p>

---

TuxTunes is a native desktop app built on **Tauri 2** (Rust backend) and **Angular 22**
(zoneless, signals, standalone components), with **mpv** driving playback and **SQLite**
holding the library. It reads a real iTunes `.itl` database — tracks, playlists, folder
hierarchy, smart-playlist rules, play counts, ratings — and reconciles it into a local
library that keeps working after iTunes is gone.

## Highlights

**Library**

- Imports iTunes `.itl` databases directly (via [`itl-rs`](https://crates.io/crates/itl-rs)) —
  no XML export needed — including smart-playlist criteria decoded from the binary format.
- Repeatable **reconciliation**, not a one-shot import: re-run a sync source and TuxTunes
  diffs tracks and playlists (insert / update / delete) instead of duplicating your library.
- **Path remapping** rewrites Windows/macOS media paths (`--map FROM=TO`) onto your Linux
  filesystem, with relink and verify passes for anything that moved.
- Tag reading via [`lofty`](https://crates.io/crates/lofty), embedded + folder artwork
  extraction, and content hashing for duplicate and move detection.
- **Network libraries**: play music straight from a NAS. Mount the share (SMB/NFS, a gvfs
  mount, a drive letter or UNC path) and add the folder in Settings → Network Libraries.
  Tracks are added in place: copy-on-add, Reorganize, Reclaim Space and keep-organized never
  copy, move, rename or trash them (Move to Trash, which you ask for, still does). While the
  share is offline they stay in the library instead of being flagged missing, and playing
  one says the NAS is unreachable instead of skipping through the rest of the share. Play,
  scans, Verify and artwork lookups give up on a hung mount after a few seconds rather than
  freezing; tag edits and the CLI do not yet. Verify only checks that these files are present
  instead of re-hashing the NAS, scans show their progress, and mpv reads ahead into a 64 MiB
  cache so playback rides out network hiccups.
- Optional **managed library**: files are organized on disk from a template scheme —
  `{album_artist}/{album}/{disc:02}-{track:02} - {title}.{ext}` by default — and re-filed
  automatically when metadata changes (`keep_organized`).

**Playback**

- [libmpv](https://mpv.io/) backend: broad codec support, **gapless playback** via
  next-track prefetch, ReplayGain (off / track / album), device selection and exclusive mode.
- Play counts, skip counts, and last-played timestamps tracked the way iTunes did —
  a finished track counts as a play, an early skip counts as a skip.
- Volume persisted across launches.

**File conversion**

- Convert any track to **FLAC** or **M4A** (ALAC or AAC) from the track list's
  right-click menu, with every encoder knob exposed in Settings → Conversion:
  FLAC compression level, sample rate, bit depth; ALAC/AAC, VBR quality or CBR
  bitrate. The defaults are lossless and source-native — nothing is resampled or
  requantised unless you ask.
- Tags and cover art are carried across (a cover the containers cannot hold is
  re-encoded to PNG, a broken one dropped rather than failing the track); the
  original file is left untouched. Converted files are added to the library as
  their own tracks, in place, by default (switch it off in the same tab).
- Output is written to a hidden scratch file and renamed into place only when the
  encoder finishes, so a failure, a cancel, or a crash never leaves a half-written
  track behind, and **Overwrite** refuses to replace a file the library references.
- Live per-file percentage in the status bar, a **Cancel** that stops the
  batch, and a failure tally left in the bar when a batch lost files (the
  per-file reasons are on the settings tab). Requires `ffmpeg` on PATH; without
  it the Convert menu items are greyed out.

**Smart playlists**

- Full rule engine over 26 fields (text / int / bool / date) with iTunes' operator set:
  `is`, `is not`, `contains`, `starts with`, `ends with`, `greater`, `less`, `in range`,
  `in the last`, `not in the last`, plus nested any/all groups.
- Live preview: see the matching track count while you build the rule, before saving.

**Device sync**

- Push selected playlists and albums to **Android phones and DAPs** from the Devices
  section of the sidebar, with **as little compression as possible**: anything the
  device can decode is copied bit-for-bit, never re-encoded.
- Playlists are written as UTF-8 `.m3u8` with device-relative paths — readable by
  Poweramp, USB Audio Player Pro, Musicolet, Vinyl, VLC and most DAP firmware — plus a
  native playlist object where the device supports one.
- **Mirroring is safe by construction.** TuxTunes keeps a manifest of exactly what it
  wrote to each device, and only ever deletes from that list; files you put on the
  device yourself are never touched.
- Dry-run preview before every sync: what will be copied, replaced, removed and skipped,
  and how many bytes it will move.
- Reaches devices through a **mounted path** — gvfs/mtpfs mounts, SD-card readers, and
  DAPs in USB mass-storage mode — and, on Windows, through **native MTP** (Windows
  Portable Devices, beta): attached phones and DAPs appear when you rescan, one entry per
  storage. Native MTP on Linux (libmtp) and lossless transcoding for codecs Android cannot
  decode are the next phases; see `docs/mtp-windows-verification.md` for the Windows status.

**New From Your Artists**

- A **New Releases** view in the sidebar: a cover grid of the albums, EPs and singles your
  library's artists put out in the last 90 days (30 days to a year, in Settings → New
  Releases). Compilations and DJ mixes are left out; albums you already own are badged.
- Release data comes from [MusicBrainz](https://musicbrainz.org/) and covers from the
  Cover Art Archive. Artists are looked up once and cached, reusing any MBIDs the genre
  resolver already found, and one query covers 25 artists, so later checks are quick.
- Each card opens the release on **Qobuz**. With a Qobuz app ID set, it opens the exact album
  page and shows Qobuz's cover. Without one, it opens a Qobuz search.
- Nothing is sent anywhere until you press **Check for New Releases** the first time;
  after that the feed refreshes itself once a day.

**Desktop integration**

- **MPRIS2** — play/pause/next/previous and metadata from your DE, media keys, and
  panel applets.
- **Keyboard media keys** — play/pause, stop, next, and previous work directly while the
  window is focused. GNOME and KDE route them to MPRIS globally out of the box. On
  compositors without a media-key daemon, bind the keys to the MPRIS interface yourself
  (no `playerctl` needed); a compositor binding consumes the key before the window sees
  it, so it replaces the in-app handler for that key rather than adding to it. The
  target for each key is:

  ```sh
  busctl --user call org.mpris.MediaPlayer2.tuxtunes /org/mpris/MediaPlayer2 org.mpris.MediaPlayer2.Player PlayPause   # XF86AudioPlay
  busctl --user call org.mpris.MediaPlayer2.tuxtunes /org/mpris/MediaPlayer2 org.mpris.MediaPlayer2.Player Stop        # XF86AudioStop
  busctl --user call org.mpris.MediaPlayer2.tuxtunes /org/mpris/MediaPlayer2 org.mpris.MediaPlayer2.Player Next        # XF86AudioNext
  busctl --user call org.mpris.MediaPlayer2.tuxtunes /org/mpris/MediaPlayer2 org.mpris.MediaPlayer2.Player Previous    # XF86AudioPrev
  ```

  - labwc (XFCE 4.20 on Wayland uses it; `~/.config/xfce4/labwc/rc.xml`, else
    `~/.config/labwc/rc.xml`), inside `<keyboard>`, then `labwc --reconfigure`:
    `<keybind key="XF86_AudioPlay"><action name="Execute" command="busctl …"/></keybind>`
  - sway: `bindsym XF86AudioPlay exec busctl …`
  - Hyprland: `bind = , XF86AudioPlay, exec, busctl …`

  Substitute `playerctl play-pause` and friends if you prefer a binding that targets
  whichever player is active.

- System tray, desktop notifications on track change, light/dark/system theming that
  follows `prefers-color-scheme`.
- Multiple library views: track list, album grid, artist split view, and a
  multi-column browser; context menus throughout (playlist management, reveal in file
  manager, move to trash).

## Install

### Arch Linux (AUR-style PKGBUILD)

```bash
git clone https://github.com/quinnjr/tuxtunes.git
cd tuxtunes/packaging
makepkg -si
```

Installs `tuxtunes` (GUI) and `tuxtunes-cli` (headless sync), plus a desktop entry and
icons. Build dependencies are `git`, `cargo`, `nodejs`, and `npm`; pnpm is used from
`PATH` if present and otherwise fetched at the version pinned in `package.json` via
`npx`, so it is deliberately not a makedepend (Arch's `pnpm` package conflicts with an
npm-global install). To build from a local checkout instead of cloning again:

```bash
TUXTUNES_SRC=file:///path/to/tuxtunes makepkg -si
```

### Runtime dependencies

`webkit2gtk-4.1` · `gtk3` · `libayatana-appindicator` · `mpv` · `sqlite` · `dbus` ·
`openssl` · `xdg-utils`

Optional: `ffmpeg` — required only for file conversion (FLAC / M4A).

## Build from source

**Toolchain:** Rust 1.100.1+ (2024 edition) · Node.js 22+ · pnpm 11+ ·
`libgtk-3-dev`, `libwebkit2gtk-4.1-dev`, `librsvg2-dev`, `libayatana-appindicator3-dev`,
`libssl-dev`, `libmpv-dev`, `pkg-config`

> This repo is **pnpm-only** — `npm install` will not produce a working tree.

```bash
pnpm install
cargo install prax-typegen --version '^0.8.2'   # once
pnpm run codegen                                # schema.prax → TS + Zod models
pnpm exec tauri dev                             # run the app
pnpm exec tauri build                           # release bundle
```

`tauri dev` starts the Angular dev server on **:4300** and launches the shell against it.
For frontend-only work, `pnpm start` serves the UI alone (Tauri `invoke` calls will fail).

### Windows

**Toolchain:** Rust 1.100.1+ (MSVC) with the Visual Studio C++ build tools · Node.js 22+ ·
pnpm 11+ · [7-Zip](https://www.7-zip.org/) · WebView2 (preinstalled on Windows 11).

Windows has no system libmpv, so fetch a prebuilt one first (the
[shinchiro](https://github.com/shinchiro/mpv-winbuild-cmake) build that mpv.io links):

```powershell
pwsh scripts/fetch-libmpv.ps1        # → src-tauri/mpv (or set TUXTUNES_MPV_DIR)
pnpm exec tauri dev
pnpm exec tauri build --bundles nsis # installer ships libmpv-2.dll beside the exe
```

The build script links against it and copies `libmpv-2.dll` next to the built
executables, so `cargo test` and `tauri dev` work without touching `PATH`. Put
`ffmpeg` on `PATH` for file conversion. Linux desktop integration (MPRIS, the
D-Bus media keys) is not available on Windows; everything else is.

## `tuxtunes-cli`

Headless management of iTunes sync sources — useful for scripting, cron, or a first
import before you ever open the GUI.

```bash
# Import audio straight into the library (files or folders, recursively).
# Added files are copied under the managed library root, like the GUI's
# Add Folder; re-running skips files that are already imported.
tuxtunes-cli import ~/Music/_incoming

# Trash the source files importing left behind. Each original is
# hash-verified against its managed copy first and goes to the system
# trash, never unlink.
tuxtunes-cli reclaim

# Re-read each track's file tags and fill in any track/disc number the
# library is missing — rows imported before the probe read them, or
# FLAC/OGG files whose DISCNUMBER is written as "current/total". Numbers
# already set are never overwritten and user-edited rows are left alone;
# safe to re-run.
tuxtunes-cli rescan-tags

# Point at an iTunes library and remap its media paths
tuxtunes-cli source add \
  --name "Old Windows library" \
  --map 'C:\Users\me\Music=/home/me/Music' \
  /mnt/windows/Users/me/Music/iTunes/iTunes\ Library.itl

tuxtunes-cli source list
tuxtunes-cli sync run --all      # or: sync run <id>
tuxtunes-cli source remove <id>

# Genre cleanup + per-artist playlists, in three re-runnable steps.
# resolve asks MusicBrainz what each artist plays (1 request/sec, cached
# in genre_map.json beside the database; hand-edit an entry and mark it
# "source": "manual" to pin it). apply writes those genres onto every
# track row and file tag. rebuild replaces the synced smart playlists and
# folders with one folder per genre, each holding "All <Genre>" plus one
# smart playlist per artist with at least --min-tracks tracks.
tuxtunes-cli genres resolve
tuxtunes-cli genres apply --dry-run     # then without --dry-run
tuxtunes-cli genres apply --retag       # finish an interrupted file-tag pass
tuxtunes-cli genres rebuild --min-tracks 5
```

Operates on the desktop app's database by default
(`$XDG_DATA_HOME/dev.quinnjr.tuxtunes/tuxtunes.db`); override with `--db <path>`.
Progress, warnings, and a per-source `tracks +N ~N -N, playlists +N ~N -N` summary go to
stderr.

## Architecture

```
Angular 22 (zoneless, signals)            Rust / Tauri 2
──────────────────────────────            ──────────────────────────────
library.service    ──── invoke() ───────► commands/{library,playback,
playback.service                           audio,sync,smart,playlists,
sync.service                               preferences}.rs
preferences.service                                  │
theme / ui / context-menu                            ▼
                                          db/      (SQLite via Prax ORM)
                                          fs/      (ingest, organize, relink,
                                                    verify, artwork, hash)
                                          sync/    (.itl reconcile, path_map,
                                                    conflict, worker)
                                          device/  (outbound push: transport,
                                                    layout, manifest, m3u8)
                                          playback/(libmpv engine, prefetch,
                                                    ReplayGain, stats)
       ◄──── listen() ── events ───────── integration/ (MPRIS, tray, notify)
       (track-changed, position-update,
        sync-progress, organize-applied)
```

**Data model.** The schema lives in `src-tauri/prax/schema.prax` and is the single source
of truth: [Prax ORM](https://crates.io/crates/prax-orm) generates Rust types at compile
time, and `prax-typegen` generates the TypeScript + Zod models under
`src/app/models/generated`. It is deliberately denormalized to four tables — `Track`,
`Playlist`, `SyncSource`, `Preference` — plus `Device` and `DeviceObject` for device sync.

**Layout.**

| Path                        | Contents                                                                                                                   |
| --------------------------- | -------------------------------------------------------------------------------------------------------------------------- |
| `src/app/components`        | 17 standalone Angular components (sidebar, track list, transport bar, album grid, smart-playlist editor, import wizard, …) |
| `src/app/services`          | Signal-based state + the `invoke` boundary                                                                                 |
| `src-tauri/src/commands`    | Tauri command surface (~46 commands)                                                                                       |
| `src-tauri/src/db`          | Query layer over Prax/SQLite                                                                                               |
| `src-tauri/src/fs`          | Ingest, organize, relink, verify, artwork, hashing                                                                         |
| `src-tauri/src/sync`        | iTunes `.itl` reconciliation pipeline (inbound)                                                                            |
| `src-tauri/src/device`      | Outbound device sync: transports, layout, manifest, playlists                                                              |
| `src-tauri/src/playback`    | mpv engine, device config, play/skip stats                                                                                 |
| `src-tauri/src/integration` | MPRIS, tray, notifications                                                                                                 |
| `docs/plans`                | Design + implementation documents                                                                                          |

## Development

```bash
pnpm test              # Vitest, single run   (33 spec files, 342 cases)
pnpm run test:watch    # Vitest in watch mode
pnpm run test:coverage
pnpm run lint          # ESLint 10 + angular-eslint + unicorn
pnpm run format        # Prettier

cargo test   --manifest-path src-tauri/Cargo.toml --all              # 277 tests
cargo clippy --manifest-path src-tauri/Cargo.toml --all-targets --all-features -- -D warnings
cargo fmt    --manifest-path src-tauri/Cargo.toml --all
```

CI runs exactly these on every push to `main`/`develop` and on every PR: codegen, lint,
format check, and Angular build for the frontend; `fmt`, `clippy -D warnings`, and
`cargo test --all` for the backend.

Commits follow [Conventional Commits](https://www.conventionalcommits.org/) — enforced by
commitlint, with lint-staged + Prettier wired through Husky.

Tests must never touch the desktop session; anything that would shell out to `xdg-open`
is gated behind `TUXTUNES_NO_XDG_OPEN`.

## Status

Pre-1.0 and under active development on the `develop` branch. The core loop — import,
browse, play, organize, sync — works; expect rough edges elsewhere.

## Wanted: an icon

The current icon (`src-tauri/icons/icon.svg`) is a placeholder that leans far too hard on
Apple Music's look. TuxTunes needs an original one. If you'd like to draw it: open a PR or
an issue with an SVG that is your own work, licensed openly (CC0, CC BY, MIT, or the
project's dual Apache-2.0/MIT), and still readable at 256×256. Credit goes in Credits below.

## License

Licensed under either of

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE) or
  <http://www.apache.org/licenses/LICENSE-2.0>)
- MIT license ([LICENSE-MIT](LICENSE-MIT) or <http://opensource.org/licenses/MIT>)

at your option.

### Contribution

Unless you explicitly state otherwise, any contribution intentionally submitted for
inclusion in the work by you, as defined in the Apache-2.0 license, shall be dual licensed
as above, without any additional terms or conditions.

### Third-party licenses

The dual license above covers TuxTunes' own source. Distributed binaries additionally
link against **libmpv**, which is **LGPL-2.1-or-later** (GPL-2.0-or-later if built with
its GPL-only components). TuxTunes links it dynamically against the system library, which
satisfies the LGPL, but anyone redistributing a build inherits that obligation — ship the
LGPL text and keep libmpv replaceable. The Windows installer bundles a prebuilt
`libmpv-2.dll` (shinchiro's build, which includes GPL components), so redistributing it
carries GPL-2.0-or-later obligations for that DLL. Other dependencies carry their own terms; see
`Cargo.lock` and `pnpm-lock.yaml`.

## Credits

Built on [Tauri](https://tauri.app), [Angular](https://angular.dev),
[mpv](https://mpv.io), [Tailwind CSS](https://tailwindcss.com),
[Prax ORM](https://crates.io/crates/prax-orm), [itl-rs](https://crates.io/crates/itl-rs),
and [lofty](https://crates.io/crates/lofty).

Not affiliated with or endorsed by Apple Inc. iTunes is a trademark of Apple Inc.
