# Changelog

All notable changes to Usque GUI are documented here. The format is
based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to
[Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [0.1.4] - 2026-12-15

### Added

- Auto-reconnect watchdog for stalled connections (connected with
  a trickle of traffic but pages never load — previously fixed by
  manually disconnecting and reconnecting). While connected, a
  WARP trace health check runs every 5 seconds with a 3-second
  timeout; two consecutive failures trigger an automatic
  disconnect + reconnect of the same profile (worst-case
  detection about 13 seconds). A fast stall path samples TUN
  traffic every second: tx flowing while rx stays near zero for
  5 seconds runs a trace immediately, and one failed trace then
  reconnects right away (detection about 8 seconds); a single
  failed trace without a stall never reconnects. Up to 5 attempts
  with 5/15/30/60-second backoff, then it stops with a clear
  notice instead of looping. A lost physical network (hotspot
  off, no physical default route) pauses reconnects without
  consuming attempts. Manual disconnect, profile switching, the
  wizard, and uninstall cancel the watchdog; the Home screen
  shows the reconnect status with a cancel button. Toggle
  "Auto-reconnect saat koneksi macet" in Settings (global, on by
  default).

## [0.1.3] - 2026-12-11

### Fixed

- TUN from the AppImage failed right after a successful helper
  install: the GUI sent the helper a `core_path` inside the
  AppImage FUSE mount (`/tmp/.mount*/usr/lib/usque-gui/usque-core`),
  which the root helper cannot see (the mount is private to the
  mounting user and changes every run). The GUI now sends the
  installed, root-owned core (`/usr/local/bin/usque-core` or
  `/usr/lib/usque-gui/usque-core`) for TUN starts, and the helper
  itself falls back to its own installed sibling core whenever
  the requested `core_path` is unreadable, inside an AppImage
  mount, or not root-owned — it never spawns a core that is not
  root-owned, executable, and not group/other-writable. The
  fallback is logged in the start stage.
- Duplicate "register: menjalankan core register…" log lines (and
  a possible duplicate core register run) when register was
  triggered twice in quick succession; a second register call
  while an account operation is running is now ignored.
- Deleting the installed core manually while the helper stays
  installed no longer produces a raw TUN error: the helper
  reports "core terpasang tidak ditemukan; pasang ulang helper"
  in its status (stage `validasi`), and the GUI Home screen
  shows that notice with a "Pasang ulang helper" button when
  TUN mode is selected. Proxy mode, register, and diagnosis
  keep using the bundled core and are unaffected.
- Uninstall now removes every artifact the new install paths
  create: the installed core (`/usr/local/bin/usque-core` and
  `/usr/lib/usque-gui/usque-core`), `/usr/local/bin/usque-helper`,
  the per-user Zero Trust callback handler
  (`~/.local/share/applications/usque-gui-zt.desktop`, plus its
  `mimeapps.list` entries), the install staging cache
  (`~/.cache/usque-gui`), and the callback state files
  (`zt-pending.json`, `zt-token.txt`, `gui.lock`). The GUI
  uninstall confirmation lists the files that will be removed,
  the summary reports what was actually removed and anything
  left behind, and the uninstall script verifies at the end
  that no listed artifact remains.

## [0.1.2] - 2026-12-11

### Fixed

- Helper install from the AppImage failed with exit 126
  ("Permission denied") after the password prompt: the AppImage
  FUSE mount under `/tmp/.mount*` is private to the mounting
  user, so the root `pkexec` process could not read the install
  script or artifacts inside it. The GUI now stages the install
  payload (scripts, packaging files, and the GUI/helper/core
  binaries) into a regular user cache directory
  (`~/.cache/usque-gui/install-staging`, world-readable modes,
  atomic copies with size verification) and runs `pkexec`
  against the staged copy, for every package layout. The
  staging directory is removed after install/uninstall
  finishes, and a staging failure is reported before any
  password prompt.

## [0.1.1] - 2026-12-11

### Added

- "Run wizard again" button in Settings and on the uninstall
  completion screen: resets onboarding (step and terms) and
  shows the first-run wizard again while keeping accounts,
  profiles, and settings. The uninstall confirmation now spells
  out that keeping the config means the next launch goes straight
  to the main screen without the wizard, while wiping the config
  starts from zero including the wizard.

### Fixed

- TUN can now be installed from the AppImage alone: the AppImage
  bundles the helper install/uninstall scripts and packaging
  files, and the GUI discovers them in the AppImage layout
  (`usr/share/usque-gui/scripts`, artifacts in
  `usr/lib/usque-gui`). Previously TUN from the AppImage only
  worked when the helper had already been installed from the zip
  or AUR package.
- The Zero Trust callback handler registered from an AppImage now
  points at the `.AppImage` file itself instead of the temporary
  mount path, so token capture keeps working after the AppImage
  is closed and reopened.

## [0.1.0] - 2026-12-11

First public release. Everything below was verified on a real
CachyOS machine on an app-quota network before release.

### Added

- WARP over MASQUE in two modes: Proxy (SOCKS5/HTTP, no root) and
  TUN (system-wide incl. UDP/DNS) through a privileged helper with
  polkit authorization, route/DNS journaling, verified cleanup and
  crash recovery.
- SNI-bug support: replaceable SNI with HTTP/2-over-TCP transport
  for app-quota networks, plus automatic diagnosis that finds and
  remembers a working endpoint/SNI/transport combination.
- First-run wizard (six steps, resumable): intro, permissions,
  terms, identity, settings, connection test.
- Accounts & profiles: multiple WARP accounts (free, WARP+, Zero
  Trust, config import) and multiple network profiles per account,
  switchable from the home screen and the tray.
- Zero Trust enrollment with automatic token capture through the
  `com.cloudflare.warp://` callback handler, team-name field with a
  "Get token" browser flow, and manual console fallback.
- Tray integration: hide-to-tray on close, connect/disconnect/
  stop-and-quit, profile submenu, traffic rate in the tooltip.
- System-proxy checkbox for GNOME/KDE with clean restore.
- Traffic indicator (TUN byte counters, sparkline, session totals)
  and leveled diagnostics (Error/Warning/Info/Debug filters,
  copy/export, secret redaction).
- Clean uninstall from the GUI with an optional config wipe.
- Packaging: AUR `PKGBUILD`, release zip with one-time helper
  install, AppImage, desktop entries and icons.
- One-time authorization: after the helper install, TUN
  connect/stop needs no further password prompt.

### Changed

- Default transport for new users is HTTP/2 (the combination proven
  on app-quota networks) instead of QUIC auto-detection.
- Zero Trust profiles use the Zero Trust endpoint (162.159.197.x)
  discovered at enrollment and try the profile SNI bug first,
  matching the proven mobile-client behavior.
- The window defaults to 960×680 (minimum 720×520) with centered,
  scrollable content on every screen.

### Fixed

- Hide-to-tray on Wayland/KDE: the GUI runs on the X11/XWayland
  backend and unmaps directly, and stays hidden because hidden
  frames are event-driven instead of periodic repaints.
- Transient core errors during connect (anycast key-pinning races)
  no longer poison the session state machine.
- Disconnect can no longer get stuck: helper stop is time-bounded
  with forced cleanup, profile switches queue until disconnected,
  and the GUI offers a force-stop escape.
- WARP+ license rejection ("Too many connected devices") is shown
  as a clear, dismissible notice instead of a raw API error.
- Registering an account while connected no longer conflicts with
  the session state machine.
- Zero Trust enrollment tokens arriving multiple times are
  deduplicated, and repeated core errors are summarized instead of
  flooding the log.

[0.1.0]: https://github.com/BlueHat358/usque-gui/releases/tag/v0.1.0
