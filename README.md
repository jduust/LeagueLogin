# League Login

A lightweight Windows tray app for switching between League of Legends accounts. Passwords are kept in Windows Credential Manager (DPAPI-encrypted, never plain text), and the Riot Client login is automated in the background with UI Automation. Riot is never brought to the front.

Version 2 is a rewrite in Rust: one ~8 MB exe, about a third of the memory of 1.x, 0% CPU when idle, and updates that install with one click (or on their own, if you opt in).

<img width="380" alt="Account list" src="docs/accounts.png" /> <img width="380" alt="Settings" src="docs/settings.png" />

---

## Trust & security

> **Building from source is strongly recommended.**

This app stores your Riot passwords. Don't run executables from the internet that handle credentials, including this one, without reviewing the source first. Everything is in this repository: read it, build it, and know what runs on your machine. The pre-built installer is a convenience, and **you use it at your own risk.**

- Passwords never leave Windows Credential Manager, except in an encrypted backup you create yourself (see [Backups](#moving-accounts-to-another-pc)).
- Passwords are never written to the log. UI dumps in the log hide anything that looks like an e-mail address and never include field values.
- Updates are only installed if they carry a valid **Ed25519 signature** from the release key (see [Updates](#updates)).

---

## Download

**New install:** [**Download LeagueLogin-Setup.exe**](https://github.com/jduust/LeagueLogin/releases/latest/download/LeagueLogin-Setup.exe) and run it.

- It installs League Login for your Windows user only, so it needs **no admin rights**.
- It goes to `%LocalAppData%\Programs\LeagueLogin`, with a Start menu shortcut, an optional desktop shortcut, and optional start with Windows.
- If an older all-users install of League Login is on the PC (1.x or the 2.0 MSI), Setup removes it first. Windows asks for permission once; your accounts and settings are kept.
- Uninstall from **Settings → Apps**. You choose whether to keep or delete your saved accounts.
- Requires Windows 10 or 11 (x64); no runtime needed.

> **SmartScreen:** Windows may show "Windows protected your PC" because the installer isn't code-signed. Click **More info → Run anyway**. Updates never show this; it only appears for a file downloaded in a browser.

### Upgrading from 1.x

Click **Download & install** on the update banner in 1.x (or Settings → **Check now**); nothing else is needed.

- 1.x installs [**LeagueLogin-2.0.0-x64.msi**](https://github.com/jduust/LeagueLogin/releases/latest/download/LeagueLogin-2.0.0-x64.msi). You can also run that file yourself: it replaces any 1.x install in place (one admin prompt, as before) and opens the new version.
- From then on League Login updates itself to the newest version, without admin rights.
- To switch to the no-admin per-user install as well, run `LeagueLogin-Setup.exe` once.
- Your accounts, preferred account, launch history and settings carry over. They use the same Credential Manager entries and the same `%LocalAppData%\LeagueLogin` files.
- Your "start with Windows" and desktop-shortcut choices are kept.

---

## Features

### Accounts
- One click logs into any account. Clicking another account mid-login cancels the current one and switches.
- **Star a preferred account**: it's pinned to the top and used for log-in-on-startup.
- Sorted by preferred, then most recently used, then name. Each account shows "2 hr ago · 17 launches".
- ⋯ / right-click menu: Log in · Copy username · Set as preferred · Edit · Remove.
- Search appears once you have 6 or more accounts (Enter logs into the first match).
- Renames keep the usage history and the preferred star.

### Login automation
- Fills the Riot sign-in form in the background (UI Automation `ValuePattern` and `PostMessage`). Riot is never brought to the front.
- **Clean switches by default:** like 1.x, it closes Riot and League and starts the client fresh, which avoids Riot's sign-out quirks. Settings → *Fast account switching* (opt-in) reuses an open Riot Client instead: it signs the current account out and the new one in, which is quicker but occasionally gets stuck.
- **2FA:** when Riot asks for the e-mailed code, League Login pops up and asks for it. A full 6-digit code is submitted automatically, and *Remember this app for 30 days* is ticked for you (can be turned off).
- **Launches League through the Riot Client's own API** instead of clicking buttons. It can't click the "Play" button of a video on the home screen. A guarded button click is only the fallback.
- Patch-aware: waits for Riot to finish updating League before launching.

### Startup & tray
- Start with Windows (quietly in the tray), optionally logging into your preferred account. Skipped if Riot or League is already running.
- Tray menu with every account, and a taskbar Jump List (right-click the taskbar button).
- **Single instance:** opening League Login again brings up the running copy instead of starting a second one.
- Resizable window (drag the grip in the bottom-right corner). The size is remembered.

### Moving accounts to another PC
Settings → **Backup → Export** writes a `.llbackup` file, encrypted with a passphrase you choose:
- **Argon2id** (64 MiB, 3 passes) and **XChaCha20-Poly1305**.
- The file header is authenticated too, so a tampered file is rejected.
- Names and usernames are encrypted as well as passwords.

On the other PC: Settings → **Import**, pick the file and enter the passphrase. Accounts that already exist are skipped unless you choose to replace them. **The passphrase can't be recovered.**

### Updates
League Login checks GitHub once a day (Settings → Updates → *Check for updates*). When there's a new version:

- **By default it asks first.** A banner offers **Download & install**. One click downloads it, verifies it and restarts into the new version. The ✕ skips that version.
- **Install updates automatically** (off by default, opt-in) downloads in the background instead. It switches over the next time the app is in the tray and no login is running. If the window is open, a banner offers **Restart**.

Either way:
- The update goes to `%LocalAppData%\LeagueLogin\app\<version>\`, so no admin prompt is needed.
- It's only used if it carries a valid **Ed25519 signature** from the release key, bound to its version number. The public key is built into the app. Anything else is deleted, so a tampered or corrupted download never runs.
- The download uses Windows' own TLS and certificate store.

The installed exe in `Program Files` stays the entry point (shortcuts, startup, Jump List). It checks the newest verified version in the update folder again and hands over to it.

---

## Building from source

| Tool | For |
|---|---|
| [Rust](https://rustup.rs) (stable, 2024 edition) | everything |

```powershell
cargo build --release          # target\release\LeagueLogin.exe (+ leaguelogin-cli.exe)
cargo test
```

`LeagueLogin.exe` is the whole app, and also its own installer: run under a name containing `setup` (or with `--install`), it shows the install window (`src/install.rs`, `src/gui/setup.rs`). Under any other name it runs as a portable app. The `leaguelogin-cli` tool does the same from a terminal (`list`, `login <account>`, `add`, `remove`, `export`, `import`, `status`, `dump-ui`).

### Making a release

```powershell
# once: create the update-signing key (private half goes to %USERPROFILE%\.leaguelogin\ — back it up!)
cargo run --release --bin release-sign -- keygen
# bump `version` in Cargo.toml, then:
.\build-release.ps1
```

This produces four files in `dist\`. **Attach all four** to a GitHub release tagged `v<version>`, marked as the latest release (not a pre-release):

| File | Used by |
|---|---|
| `LeagueLogin-Setup.exe` | new installs |
| `LeagueLogin-x64.exe` | in-app updates for 2.x (same file as the setup) |
| `LeagueLogin-x64.exe.sig` | its signature; without it 2.x users only get a "download manually" banner |
| `LeagueLogin-2.0.0-x64.msi` | users still on 1.x: their updater only installs the first `.msi` of the latest release |

The 2.0.0 "bridge" MSI is the same file in every release; once installed, 2.0 updates itself. It and its WiX source are kept outside the repo in `%USERPROFILE%\.leaguelogin\bridge\`. Without a local copy, the script fetches it from the v2.0.0 release. `.\build-release.ps1 -RebuildBridge` rebuilds it (2.0.0 only; needs WiX 6).

Back up `%USERPROFILE%\.leaguelogin\` (signing key + bridge MSI). If the signing key is lost, generate a new one; users then need to install the next Setup.exe by hand once.

### Testing the UI

`LEAGUELOGIN_TEST_DIR=<folder>` runs a fully isolated copy:
- settings and logs go to that folder;
- credentials use a separate `LeagueLoginTest_` prefix;
- nothing is written to the Run key or the Jump List; installs go to `<folder>\Programs`, shortcuts to `<folder>\StartMenu` and `<folder>\Desktop`, and the Apps & Features entry to `HKCU\Software\LeagueLoginTest`;
- the window is titled "League Login (test)".

`tools/ui_driver.rs` (`ui-driver.exe`) clicks, types and takes screenshots through UI Automation without touching the real mouse, for example:

```powershell
ui-driver click "Add account" set "Riot username" "someone" expect "Enter the password." shot out.png
```

---

## Logs

`%LocalAppData%\LeagueLogin\debug.log` (Settings → About → **Open log**).

If a login gets stuck, the log also gets a snapshot of the Riot Client's UI tree (names, ids and control types, never values), which is usually enough to diagnose it. Attach the log to bug reports.

---

## How it works

1. Close Riot and League, then start `RiotClientServices.exe` with `--force-renderer-accessibility`, which UI Automation needs. The client is found via Riot's `RiotClientInstalls.json`, then the `riotclient:` URL handler, then a drive scan. (With *Fast account switching* on, an open client is reused instead, as long as League isn't running: the current account is signed out through the Riot Client's local API.)
2. Wait for the sign-in screen and fill username and password via `ValuePattern`, then submit with a posted Enter.
3. Watch the local API (`rso-authenticator`) for a 2FA prompt. If one appears, ask you for the code and enter it.
4. Confirm the login through the API, then ask the Riot Client to launch League (`product-launcher`), waiting out any patch first.

## Credential storage

Each account is a Credential Manager entry `LeagueLogin_<name>` (`CRED_TYPE_GENERIC`, `CRED_PERSIST_LOCAL_MACHINE`), encrypted by Windows (DPAPI). You can see or delete them under **Control Panel → Credential Manager → Windows Credentials**.

Non-secret data (launch history, preferred account, settings) lives in `%LocalAppData%\LeagueLogin\accounts.json` and `settings.json`. These survive uninstall and reinstall.

## Repository layout

| Path | What |
|---|---|
| `src/` | the app (`src/gui/`) and the shared login, Riot, credential and update code |
| `src/main.rs` | `leaguelogin-cli` |
| `tools/` | release signing, UI-test driver and scripts |
| `Assets/` | app icon |

League Login 1.x (C#/WPF) lives on in the git history (tags `v1.0.0`–`v1.1.0`).

## License

MIT
