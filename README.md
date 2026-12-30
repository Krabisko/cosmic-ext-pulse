# Pulse Desktop

![Pulse dashboard, alerts and uptime history](docs/showcase.webp)

[Watch the full video](../../releases/latest)

A COSMIC desktop companion to the Android app **Homelab Pulse**. It shows whether your machines are up, with CPU, memory, temperature and network, wakes and suspends PCs, runs one-tap actions, controls Proxmox guests, reads service status (Pi-hole, Jellyfin, Plex, Home Assistant, Sonarr, Radarr, UPS, Proxmox, OPNsense, TrueNAS), keeps uptime history and alerts, and adds what a phone should not have: an SSH terminal and an SFTP file browser.

Three programs, one codebase (Rust, libcosmic):

| Program | What it is |
|---|---|
| `pulse-desktop` | The window app (dashboard, machines, alerts, analytics, scan, settings, help) |
| `pulse-applet` | A COSMIC panel applet: status icon, popup with every machine, Wake / Sleep, Pi-hole pause |
| `pulsed` | A background service (systemd user service): checks every 30 s, alerts, history. The app and applet talk to it over D-Bus |

Colours, light or dark, corner radius and window transparency come from the active COSMIC theme and follow it live. Shapes and motion follow Material 3 Expressive.

## Build and run

Needs Rust, a C compiler, `pkg-config`, and the wayland and libxkbcommon development files.

```bash
git clone https://github.com/Krabisko/cosmic-ext-pulse.git
cd cosmic-ext-pulse
cargo build --release
PULSE_DEMO=1 target/release/pulsed &   # optional: demo data, no network, nothing stored
target/release/pulse-desktop
```

`pulse-desktop` starts `pulsed` by itself if it is not running. Tests: `cargo test --workspace` (needs `sshd`, `ssh-keygen` and `dbus-daemon`; tests that need them skip themselves when missing).

Install for your user, without root: `packaging/install-local.sh` (and `--remove`). An Arch package: `cp packaging/PKGBUILD . && makepkg -si`. See [docs/SETUP-DESKTOP.md](docs/SETUP-DESKTOP.md).

## How it relates to the phone app

The servers are the same: `pulse-stats`, `pulse-wake`, `pulse-run`, and the same forced-command rule. The desktop makes its **own** four Ed25519 keys (wake, suspend, stats, actions) and keeps them in the Secret Service (KWallet or GNOME Keyring). The phone's keys never leave the phone. So every machine needs its setup script run **once more**, from Pulse Desktop's Setup and help page, to also accept the desktop's keys. The scripts add lines; they do not remove the phone's.

Settings > Backup imports the phone's backup file (machines and homelabs; keys and tokens are never in it).

## Security model

- Each key may run exactly one command on a machine (`restrict,command=…` in `authorized_keys`). A stolen desktop key can only wake, suspend, read stats or run an action you wrote on that machine.
- Actions run as root on the machine. Only put commands there you would run as root.
- Tokens and private keys live in the Secret Service, never in a file. If it is locked, Pulse says so; there is no plaintext fallback.
- SSH host keys and self-signed certificates are trusted on first use and refused if they change. Tokens are never sent to a redirect target. Replies are capped at 1 MiB.
- Any program running as you on your session bus can call the daemon (Wake, Suspend, RunAction). That is the usual desktop trust boundary; do not run untrusted programs as your user.
- The terminal and file browser use **your own** SSH keys (ssh-agent, then unencrypted keys in `~/.ssh`), never the forced-command keys.

## Known limits

- The terminal has no text selection or copy yet, and one shell per app (no tabs).
- Alerts are shown as COSMIC desktop notifications through the standard notification service; there is no in-app history of alerts beyond the incident list.
- No app lock (the COSMIC session lock is the lock), no widget, no Quick Settings tile (the applet replaces them).

## License

MIT, see [LICENSE](LICENSE). COSMIC belongs to System76; this project is not connected with them.
