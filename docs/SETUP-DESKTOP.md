# Setting up Pulse Desktop

Nothing here changes your system until you choose to. Each step says who runs it.

## 1. Build and install (you)

```bash
cargo build --release
packaging/install-local.sh                 # copies to ~/.local, no root
systemctl --user enable --now pulsed.service
```

To undo: `packaging/install-local.sh --remove`. Your machines and history in `~/.local/share/homelab-pulse-desktop` are kept.

## 2. Add the panel applet (you)

COSMIC Settings, Desktop, Panel (or Dock), Configure panel applets, add **Pulse**. If you keep a known-good panel layout, back it up first (`~/.config/cosmic/com.system76.CosmicPanel.Panel/`).

## 3. Add your machines

Open Pulse. Either import the phone's backup (Settings, Backup) or use **Scan network** and **Add**. For each machine fill in the address, MAC (for Wake), and an SSH user (`pulsesleep` on a PC, `pulsewake` on the relay).

## 4. Let the machines accept the desktop's keys (you, with sudo on each machine)

Setup and help, choose the script, **Make the script**, **Copy**, paste it into a bash terminal on that machine. It asks for your password once (sudo) and is safe to run again. Back up the machine's `~/.ssh/authorized_keys` of that user and `/etc/sudoers.d/` first if you want to be able to revert. Until this is done the desktop shows machines as up or down but has no stats, and Wake, Suspend and Actions answer with an error.

- **PC script:** creates the locked user `pulsesleep`, a sudoers rule for `systemctl suspend`, `pulse-stats`, and the two key lines.
- **Relay script (Proxmox shell):** installs `etherwake`, `pulse-wake` and the wake and stats key lines. Then enter the relay address in Settings.
- **Actions script:** installs `pulse-run`; put executable files in `/etc/homelab-pulse/actions`.

## 5. Terminal and Files

On a machine's **Edit** tab set **Terminal login** to your own user on it, save, and use the Terminal and Files tabs. They use your SSH agent or `~/.ssh` keys.

## Phone backup (optional, you)

Copies new and changed files from an Android phone's shared storage to a folder on this PC, over USB.
Nothing is ever deleted from the PC copy; a file that changed on the phone overwrites the old copy, unless you had deleted that file from the phone through Pulse (then the old copy is renamed).

1. Install `android-tools`. On the phone, turn on **USB debugging**, plug it in and tap **Allow**.
2. In Pulse, open **Phone backup** and choose an existing folder.
3. Press **Back up now**. To start from the phone, turn on **Settings > Advanced > Phone backup** in Homelab Pulse, then press **Open on phone** once.

After a backup, on either screen:

- **Verify** compares every file by checksum.
- **Delete** (verified files only): tick folders or files, then confirm with your fingerprint or screen lock on the phone. This is permanent on the phone.
- **Copy from PC to phone** puts back files that are missing on the phone. It never overwrites.

USB debugging gives this PC broad access to the phone.

## Troubleshooting

- "pulsed is not running": `systemctl --user status pulsed`, or run `pulsed` in a terminal to see why.
- "the secret store is locked": unlock KWallet (log in with your password, or open KWallet Manager). Pulse retries every five minutes.
- "The relay is outdated": run the relay script again.
- "the host key changed": expected after a reinstall; use **Forget remembered SSH host key** on the machine's Edit tab.
