# Usque GUI

[![CI](https://github.com/BlueHat358/usque-gui/actions/workflows/ci.yml/badge.svg)](https://github.com/BlueHat358/usque-gui/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/BlueHat358/usque-gui)](https://github.com/BlueHat358/usque-gui/releases)
[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](LICENSE)

*[Bahasa Indonesia](README.id.md)*

A desktop GUI for Cloudflare WARP over MASQUE on Linux, built on the
[Diniboy1123/usque](https://github.com/Diniboy1123/usque) core. It
carries UDP inside the tunnel (unlike TCP-only Xray setups), supports
SNI-bug endpoints for app-quota networks, multiple accounts and
network profiles, and Zero Trust enrollment with automatic token
capture.

> Usque GUI is an independent open-source client. It is not affiliated
> with, endorsed by, or sponsored by Cloudflare. WARP and Cloudflare
> are trademarks of Cloudflare, Inc.

## Features

- **Two modes**: Proxy (SOCKS5/HTTP, no root needed) and TUN
  (system-wide, including UDP and DNS) via a privileged helper.
- **SNI-bug profiles**: replaceable SNI + HTTP/2-over-TCP transport
  for networks where only whitelisted SNI hosts pass, turning app
  quota into regular traffic. Automatic diagnosis finds a working
  endpoint/SNI/transport combination and remembers it per profile.
- **Accounts & profiles**: multiple WARP accounts (free, WARP+,
  Zero Trust) and multiple network profiles per account — one per
  bug host, each with its own settings and diagnosis result.
- **Zero Trust**: enrollment via the `com.cloudflare.warp://`
  callback — log in in your browser and the token fills itself in.
  ZT profiles use the Zero Trust endpoint (162.159.197.x) discovered
  at enrollment, with the SNI bug tried first.
- **First-run wizard**: six guided steps (intro, permissions, terms,
  identity, settings, connection test) with resumable progress.
- **Tray**: hide to tray on close, connect/disconnect/stop-and-quit
  from the tray, profile switching, traffic rate in the tooltip.
- **System proxy**: one checkbox applies the local proxy to
  GNOME/KDE settings and restores them cleanly on disconnect.
- **Traffic indicator**: live up/down rates and session totals in
  TUN mode, trace latency in Proxy mode.
- **Auto-reconnect watchdog**: while connected, a trace health
  check plus traffic sampling watches for a genuinely stuck
  tunnel (connected, but nothing flows) and reconnects the same
  profile automatically, up to 5 attempts with 5/15/30/60-second
  backoff. Sensitivity is configurable in Settings: *Relaxed*
  (default) never drops a connection whose traffic is flowing —
  average rx above 32 KB/s vetoes trace failures — needs 3
  consecutive trace failures at low traffic (10-second interval,
  5-second timeout) or a 10-second stall plus two failed
  confirmation traces, and enforces a 5-minute cooldown after
  each auto-reconnect that only a hard stall (rx zero for 15
  seconds) can break. *Fast* keeps the old aggressive numbers
  (detection in about 8-13 seconds). Toggleable, on by default;
  a lost physical network (hotspot off) pauses it without
  consuming attempts.
- **Leveled diagnostics**: Error/Warning/Info/Debug log filters,
  copy/export, secret redaction everywhere.
- **Clean uninstall**: from the GUI — stops the tunnel, removes the
  helper, unit, polkit policy and binaries; your WARP config is kept
  unless you explicitly choose to delete it.

## Screenshots

<!-- Screenshot placeholder: add docs/screenshot-home.png and
     docs/screenshot-wizard.png, then replace this note. -->

Screenshots will be added here. The interface follows the layout of
[GeorgeXie2333/usque-app](https://github.com/GeorgeXie2333/usque-app):
a home screen with connection state and profile picker, settings,
accounts & profiles, diagnostics, and a first-run wizard.

## Installation

### AUR (Arch / CachyOS)

```bash
paru -S usque-gui   # or: yay -S usque-gui
usque-gui
```

The package installs the GUI, the privileged helper
(`/usr/lib/usque-gui/`), the systemd unit, polkit policy, desktop
entries and icons. `post_install` enables the helper and renders the
no-prompt polkit rule for the installing user.

### Release zip

Download `usque-gui-v0.1.0-linux-amd64.zip` from
[Releases](https://github.com/BlueHat358/usque-gui/releases), verify
the checksum, and extract it.

Proxy mode needs no install:

```bash
./dist/usque-gui
```

TUN mode installs the helper once (one sudo password; afterwards
connect/stop needs no prompt):

```bash
sudo bash scripts/install-helper-dev.sh ./dist
usque-gui
```

An AppImage is also attached to each release for Proxy-mode use.

### Build from source

Requirements: Rust, Go, git, and the usual GTK/Wayland/X11 dev
libraries (see `.github/workflows/ci.yml` for the exact list).

```bash
git clone --recurse-submodules https://github.com/BlueHat358/usque-gui.git
cd usque-gui
bash scripts/apply-core-patches.sh
cargo build --release
(cd core/usque && CGO_ENABLED=0 go build -ldflags="-s -w" -o ../../usque-core .)
mkdir -p dist && cp target/release/usque-gui target/release/usque-helper usque-core dist/
./dist/usque-gui
```

## Quick start

1. Launch `usque-gui`. The wizard walks you through registration,
   mode choice, settings, and a connection test.
2. **Proxy mode** works immediately. Enable *System proxy* if you
   want desktop apps to use it without per-app setup.
3. **TUN mode** asks for one graphical password prompt to install
   the helper; after that, connect/stop is prompt-free.
4. On an app-quota network, put your bug host in the profile's SNI
   field (for example `vn-oc.ruangguru.com`) and run *Automatic
   diagnosis* if the first connect fails.
5. Create one profile per bug host under *Accounts & Profiles* and
   switch between them from the home screen or the tray.
6. For Zero Trust: add an account, type your team name, press
   *Get token*, log in in the browser, approve opening Usque GUI,
   then press *Register*.

## Updates

Settings > *Update* checks the latest GitHub release from inside
the app: version + release notes, *Install update* or *Stay on
this version*, download progress, SHA256 verification against the
release checksum before anything is replaced, then a *Restart
now* button. No browser or terminal needed, and nothing installs
without your click (the optional automatic check on startup is
off by default and only notifies). The check does not use the
GitHub API (whose unauthenticated per-IP quota is exhausted on
shared egress IPs such as WARP): the version comes from the
`releases/latest` redirect and notes from the Atom feed.

While TUN is connected, the download + verification run while you
stay online; installing then asks for confirmation because TUN is
disconnected briefly: disconnect with verified cleanup, update
components + GUI, reconnect the same profile automatically, and
report each stage. Installed components are never updated in the
middle of an active TUN session — the helper holds session state
and the recovery journal, restarting it risks cleanup orphans,
and the running core would stay on the old version until
reconnect. *Update GUI only, components later* is available as a
secondary option; the leftover-components notice stays until you
update them with TUN disconnected. Restarting the GUI alone never
drops TUN: the helper daemon keeps the session and the new GUI
adopts it.

If you instead download a newer package manually and run it
directly, the home screen detects that the installed helper/core
are older and offers *Update installed components*.

## Architecture

```
┌──────────────────────────────┐   Unix socket    ┌──────────────────┐
│ usque-gui (Rust, egui/glow)  │ ───────────────► │ usque-helper     │
│ never runs as root          │  polkit-guarded  │ (Rust, root)     │
└──────────────┬───────────────┘                  └────────┬─────────┘
               │ spawns (Proxy mode)                       │ spawns (TUN)
               ▼                                           ▼
        ┌────────────────────────────────────────────────────────┐
        │ usque core (Go, Diniboy1123/usque v4.2.1 + patches)    │
        │ MASQUE / Connect-IP over HTTP/3 QUIC or HTTP/2 TCP     │
        └────────────────────────────────────────────────────────┘
```

- The GUI never runs as root. TUN route/DNS changes are done by the
  helper, which validates the peer UID, accepts a closed command
  enum, writes a recovery journal before touching routes, and
  verifies cleanup afterwards.
- The core is a pinned submodule with a small patch series
  (`patches/`) adding machine-readable status events and secret
  redaction.

## Security notes

- Authorization is asked once at helper install (a polkit rule for
  the installing user on an active local session); the helper still
  validates every request. Prefer per-action prompts? Install with
  `--prompt-polkit` or delete
  `/etc/polkit-1/rules.d/49-usque-gui.rules`.
- Account configs live in `~/.config/usque-gui/` with mode `0600`
  (directory `0700`). License keys and Zero Trust tokens are used
  once and never stored or logged.
- The local proxy binds `127.0.0.1` only.

## FAQ

**Why does the default SNI fail on my network?**
App-quota carriers only let whitelisted SNI hosts through. Put a bug
host your carrier allows into the profile's SNI field and use the
HTTP/2 transport; the diagnosis tool can search combinations for
you.

**Zero Trust connects in the mobile app but not here?**
Zero Trust uses its own endpoint range (162.159.197.x) discovered at
enrollment. Usque GUI syncs that endpoint into the account config
and tries your SNI bug first, then `zt-masque.cloudflareclient.com`.
If it still fails, press *Refresh enrollment* on the account.

**Closing the window does not quit?**
By design: X hides the window to the tray and the tunnel keeps
running. Use *Stop & Quit* in the tray to disconnect, clean up, and
exit.

**How do I uninstall?**
Settings → *Uninstall Usque*, or
`sudo bash scripts/uninstall-helper-dev.sh --yes`. Your WARP config
is kept unless you opt to delete it.

## Credits

- [Diniboy1123/usque](https://github.com/Diniboy1123/usque) — the
  MASQUE core this GUI drives.
- [GeorgeXie2333/usque-app](https://github.com/GeorgeXie2333/usque-app)
  — UI, onboarding, accounts/profiles and Zero Trust callback
  reference.

## License

[MIT](LICENSE). The `core/usque` submodule keeps its own license
(see `core/usque/LICENSE.md`).
