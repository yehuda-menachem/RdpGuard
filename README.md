<div align="center">

<img src="crates/rdpguard/icons/rdpguard.svg" width="72" alt="RdpGuard icon">

### RdpGuard

**Remote Desktop management and security for Windows.**<br>
Keeps RDP closed by default, opens it to the addresses you choose for as long as you choose, then closes it again. It also manages the RDP server's settings, users and connections, and bans password guessers. It works through the Windows Firewall rules you already have, and is driven from a desktop app, a command line or a Telegram bot.

<br>

<a href="#-quick-start"><img src="https://img.shields.io/badge/🚀_Quick_Start-06B6D4?style=for-the-badge&logoColor=white" alt="Quick Start"></a>
<a href="#-features"><img src="https://img.shields.io/badge/✨_Features-D98324?style=for-the-badge&logoColor=white" alt="Features"></a>
<a href="#-architecture"><img src="https://img.shields.io/badge/🧠_Architecture-0D1117?style=for-the-badge&logoColor=white" alt="Architecture"></a>
<a href="#-deploying-to-the-server"><img src="https://img.shields.io/badge/📦_Deploy-22C55E?style=for-the-badge&logoColor=white" alt="Deploy"></a>

<br><br>

![Version](https://img.shields.io/badge/Version-1.2.1-555555?style=flat-square)
![Language](https://img.shields.io/badge/Rust-stable-CE422B?style=flat-square&logo=rust&logoColor=white)
![Platform](https://img.shields.io/badge/Windows-10+_x64-0088CC?style=flat-square)
![UI](https://img.shields.io/badge/UI-Hebrew_RTL_and_English-6E56CF?style=flat-square)

<br>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/home-en-dark.png">
  <img src="docs/screenshots/home-en-light.png" width="820" alt="RdpGuard overview: access is open to the whitelist and closes in 41 minutes">
</picture>

<sub>The overview, in demo mode with sample data.</sub>

</div>

---

## 📑 Table of Contents

<table>
<tr>
<td valign="top" width="33%">

**Getting Started**
- [✨ Features](#-features)
- [🧠 Architecture](#-architecture)
- [🚀 Quick Start](#-quick-start)
- [🎮 Interactive Workflow](#-interactive-workflow)

</td>
<td valign="top" width="33%">

**Operations**
- [📦 Deploying to the Server](#-deploying-to-the-server)
- [🧱 Project Structure](#-project-structure)
- [🔧 Configuration Matrix](#-configuration-matrix)
- [🧪 Development](#-development)

</td>
<td valign="top" width="33%">

**Reference**
- [💡 Design Decisions](#-design-decisions--reliability)
- [🚧 Known Limitations](#-known-limitations)
- [📜 License & Credits](#-license--credits)

</td>
</tr>
</table>

---

## ✨ Features

<table>
<tr>
<td width="33%" valign="top">

### ⏳ Access Windows
Open RDP now or at a set time, from 1 minute up to 366 days. When the time is up, the default scope is applied.

</td>
<td width="33%" valign="top">

### 🎯 Five Scopes
Closed, whitelist, local network, local network plus whitelist, or everyone. "Always allowed" addresses keep access in all of them.

</td>
<td width="33%" valign="top">

### 🔒 Emergency Lockdown
Disables every inbound RDP allow rule, "always allowed" addresses included, and cancels all scheduled windows. It holds until you open a new window.

</td>
</tr>
<tr>
<td width="33%" valign="top">

### 🚫 Brute-Force Bans
Counts failed Windows logons (Security log event 4625) per address and blocks all inbound traffic from the source. Default: 5 failures in 10 minutes, banned for 60.

</td>
<td width="33%" valign="top">

### 🧷 Rule Enforcement
Every 30 seconds the RDP rules are compared with what RdpGuard last wrote. If another tool changed who can get in, the change is undone and logged.

</td>
<td width="33%" valign="top">

### 👥 Sessions
Lists RDP sessions with user and client address. Disconnect, log off, send a message, or view and control a session through `mstsc`. The connection history shows who connected, from where and for how long, from Windows' own log.

</td>
</tr>
<tr>
<td width="33%" valign="top">

### 🧰 RDP Server Settings
On/off, port, NLA, security layer and encryption. A change reverts after 3 minutes unless you confirm it, so a mistake does not lock you out.

</td>
<td width="33%" valign="top">

### 🧱 Hardening and Limits
Session time limits, device redirection, account lockout policy, the Remote Desktop Users group, ready-made `.rdp` files per user, and transport options such as UDP and AVC444.

</td>
<td width="33%" valign="top">

### 🤖 Telegram Bot
Open, close, lock down, ban and read logs from approved chats. Optional alerts for new sessions and bans.

</td>
</tr>
<tr>
<td width="33%" valign="top">

### 📡 Remote Control over SSH
Control RdpGuard on another computer in your home network, through Windows' own OpenSSH. RdpGuard opens no network port of its own.

</td>
<td width="33%" valign="top">

### 💻 Command Line
The same `rdpguard.exe` is also the CLI, using the same service requests as the app.

</td>
<td width="33%" valign="top">

### 🩺 Health Check and Logs
Shows the matched firewall rules, the listening port, and the RDP and NLA state, plus the service log and app errors.

</td>
</tr>
</table>

## 🧠 Architecture

One executable, `rdpguard.exe`, takes its role from its arguments:

| Invocation | Role |
|---|---|
| `rdpguard.exe` | Desktop app (GPUI, GPU-rendered) with a tray icon |
| `rdpguard.exe --service` | Windows service `RdpGuardService`, running as LocalSystem |
| `rdpguard.exe <command>` | Command line |
| `rdpguard.exe relay` | Server side of remote control, started over SSH |

The service does the ongoing work. The app, the CLI and the relay send it requests as JSON lines:

```
App / CLI          --> named pipe \\.\pipe\RdpGuardPipe --> service
App on another PC  --> ssh.exe --> sshd --> rdpguard.exe relay --> same pipe --> service
Telegram           --> HTTPS long polling, by the service itself
```

What happens on `rdpguard open whitelist 30`:

```
1. cli.rs        parses the command and sends Open { scope, minutes, start }
2. service.rs    checks: at least 1 minute, whitelist not empty, no other window pending
3. store.rs      saves a two-step task: open now, revert to the default in 30 minutes
4. firewall.rs   writes RemoteAddresses on the existing inbound RDP allow rules
5. service.rs    30 minutes later, reads the current default scope and applies it
```

`rdpguard-core` holds all the logic, and `rdpguard` holds the app and the CLI. [project_spec.md](project_spec.md) has the full design and changelog.

## 🚀 Quick Start

You need 64-bit Windows 10 or later, and administrator rights.

**With the installer.** Download `RdpGuard-<version>-setup.exe` from the [Releases page](https://github.com/yehuda-menachem/RdpGuard/releases/latest) and run it. It is not code-signed, so Windows SmartScreen may warn you: compare the file's SHA-256 with the one in the release notes first. The setup installs the service and adds `rdpguard` to the PATH.

**From source.** This also needs Rust stable and the Visual Studio 2022 Build Tools (C++).

```powershell
git clone https://github.com/yehuda-menachem/RdpGuard.git
cd RdpGuard
cargo build --release -p rdpguard
```

> [!WARNING]
> If you are connected over RDP while setting this up, do not skip the `trusted add` line below, and use the address the server sees you from. Without it you can be locked out when access closes, or when the service stops.

Built from source? First run `cd target\release`, then `.\rdpguard.exe service install`, and write `.\rdpguard.exe` instead of `rdpguard` below.

Then, from a new terminal running **as Administrator**:

```powershell
rdpguard trusted add 203.0.113.7 Me          # your own address: always allowed
rdpguard default                             # close RDP to everyone else
rdpguard whitelist add 198.51.100.20 Office
rdpguard open whitelist 30                   # open for 30 minutes, then close again
```

Run `rdpguard` with no arguments for the desktop app, where you can do the same.

## 🎮 Interactive Workflow

**Desktop app.** The overview says in one sentence who can connect right now, read from the firewall rules themselves, and shows who is signed in, the server's health and the bans. The other pages are Open access, Allowed addresses, Bans, Connections, RDP settings, Remote management, Settings, Health check and Logs. Closing the window hides it to the tray; starting RdpGuard again brings the same window back.

**Command line.** Scopes are `close`, `all`, `whitelist`, `local` and `local+whitelist`.

| Command | What it does |
|---|---|
| `status` | Current scope, window and number of bans |
| `open <scope> <minutes> [--at YYYY-MM-DDTHH:MM]` | Open now or at a local time, then revert |
| `close` | End the window now and apply the default scope |
| `cancel` | Cancel a window that has not started |
| `default` | Apply the default scope now. Deferred during an open window or a lockdown |
| `lockdown` | Disable every RDP rule and cancel all tasks |
| `whitelist` or `trusted`, then `list`, `add <ip> [name]`, `remove <ip>` | Edit the whitelist or the "always allowed" list |
| `sessions`, `kick <id>`, `logoff <id>` | List, disconnect or log off sessions |
| `history [n]` | Recent RDP connections: user, address, start and end |
| `msg <id or all> <text>` | Show a message in one session or all |
| `bans`, `ban <ip>`, `unban <ip>` | Manage bans. A manual ban is permanent |
| `rdp`, `rdp on`, `rdp off`, `rdp port <n>`, `rdp nla on`, `rdp nla off` | Show or change the RDP listener. A new port also moves the firewall rules and drops connections |
| `rdp security <rdp, negotiate or tls>`, `rdp encryption <low, client, high or fips>` | Transport security |
| `rdp confirm` | Keep a listener change before it reverts |
| `rdp restart` | Restart Remote Desktop Services. Connections drop |
| `rdp file <path.rdp> <address> [user]` | Write a ready-made connection file. It never holds a password |
| `rdp extras`, `rdp set <field> <value>` | Session limits, redirection, hardening, performance |
| `lockout [<attempts> <lock-min> <reset-min>]` | Windows account lockout policy |
| `rdpusers [add <name>]`, `rdpusers remove <name>` | Members of Remote Desktop Users |
| `licensing` | RDS licensing state (Windows Server) |
| `ssh [on]`, `ssh off` | Remote management from the home network |
| `logs [n]`, `diag` | Recent log lines, firewall diagnostics as JSON |
| `service <install, uninstall, start, stop or status>` | Manage the service |

`rdpguard help` lists every field that `rdp set` accepts.

**Telegram bot.** Turn it on in the app under Remote management, with a bot token and the allowed chat IDs. It accepts:

```
/status   /open <scope> <minutes>   /close   /default   /lockdown confirm
/sessions   /kick <id>   /logoff <id>   /bans   /ban <ip>   /unban <ip>   /whitelist   /logs [n]
```

- `/open all` and `/lockdown` do nothing without the word `confirm`.
- A window opened from Telegram is limited to 7 days, and `/logs` to 50 lines.
- In a group, both the group ID and the sender's own user ID must be allowed.
- Messages older than 5 minutes, or sent while the service was down, are dropped.

## 📦 Deploying to the Server

Build the installer. It needs [Inno Setup 6](https://jrsoftware.org/isinfo.php):

```powershell
winget install JRSoftware.InnoSetup
.\tools\build-installer.ps1        # creates dist\RdpGuard-<version>-setup.exe
```

The setup program installs to Program Files, adds `rdpguard` to the PATH and, unless you clear the option, installs and starts the service. The service starts with Windows, restarts after a crash, and runs from its own copy in `%ProgramData%\RdpGuard\service`.

- **Update:** run the newer setup. Without the installer, run `service install` from the new exe.
- **Verify:** `rdpguard service status`, then `rdpguard diag`.
- **Uninstall:** use Windows' installed apps list, or `rdpguard service uninstall`. Your lists, settings and logs stay in `%ProgramData%\RdpGuard`.

> [!IMPORTANT]
> Stopping or uninstalling the service leaves RDP limited to the "always allowed" list, or fully closed during a lockdown. If no scope was ever applied, the rules are left as they were.
> After uninstalling, set the scope of the Remote Desktop rules yourself in Windows Firewall.

**Remote management of a server.** Turn it on at the server, on the Remote management page or with `rdpguard ssh on`. The first time, Windows may download its OpenSSH Server. Then connect from the app on the other PC with a server administrator's user name, and a password or an SSH key.

While it is on, SSH from outside the local network is blocked, including SSH you already used, and any Windows user of the server can sign in over SSH from inside it. Turning it off stops `sshd`. Uninstalling RdpGuard leaves `sshd` and its two firewall rules in place, so turn remote control off first if you do not want them.

## 🧱 Project Structure

```
crates/
  rdpguard-core/src/     all logic, no UI
    service.rs           service loop, request handling, pipe server, install
    firewall.rs          Windows Firewall rules, scopes, enforcement, lockdown
    bruteforce.rs        failed logons from the Security log
    telegram.rs          bot commands and alerts
    remote.rs, sshd.rs   remote control: client side, server side
    rdpconfig.rs         RDP listener settings with confirm-or-revert
    rdpextras.rs         session limits, redirection, hardening, performance
    sessions.rs          Terminal Services sessions
    history.rs           past connections from the Windows log
    rdpfile.rs           ready-made .rdp files
    store.rs, model.rs   JSON files and shared types
  rdpguard/src/
    main.rs, cli.rs      role selection, command line
    ui/                  desktop app, one file per page
installer/               Inno Setup script
tools/                   installer, icon and screenshot scripts
third_party/             patched GPUI copies (Apache-2.0)
docs/                    design notes and pictures
```

## 🔧 Configuration Matrix

Change settings in the app: the normal state and the local range under Open access, automatic banning under Bans, the Telegram ones under Remote management, the rest under Settings. They are stored in `%ProgramData%\RdpGuard\Settings.json`, which only SYSTEM and administrators can open.

| Key | What it does | Default |
|---|---|---|
| `Language` | App and bot language, `he` or `en` | `he` |
| `DefaultState` | Scope applied when a window ends | `CloseRdp` |
| `LocalNetworkRange` | What "local network" means. Must be a private range to use remote control | `192.168.0.0-192.168.255.255` |
| `SuppressInternetWarning` | Hides the app's warning about opening to everyone | `false` |
| `BruteForce.enabled` | Automatic banning | `true` |
| `BruteForce.threshold` | Failed logons from one address that cause a ban | `5` |
| `BruteForce.window_minutes` | Period in which they are counted | `10` |
| `BruteForce.ban_minutes` | Length of a ban. `0` is permanent | `60` |
| `Telegram.enabled` | Runs the bot | `false` |
| `Telegram.bot_token` | Token from BotFather | empty |
| `Telegram.allowed_chat_ids` | Chats that may send commands and get alerts | empty |
| `Telegram.notify_sessions` | Alert on a new RDP session | `false` |
| `Telegram.notify_bans` | Alert on a ban | `false` |

While the bot is on, it always reports windows opening and closing, lockdowns, restored RDP rules (at most once in 10 minutes) and reverted RDP settings.

## 🧪 Development

```powershell
$env:RDPGUARD_NO_ELEVATE = 1       # build without the administrator requirement, dev only
cargo test --workspace
cargo build -p rdpguard

$env:RDPGUARD_DEMO = 1             # sample data, no service, no firewall changes
.\target\debug\rdpguard.exe
```

Set `RDPGUARD_NO_ELEVATE` only for development, never for a build you ship. `RDPGUARD_DEMO_LANG=en` starts the demo in English, and `RDPGUARD_THEME` takes `light` or `dark`. The variables that pick a page or a home-screen state are in [project_spec.md](project_spec.md).

`tools\shoot-all.ps1 -OutDir <full path>` photographs every page in demo mode. It uses the release build unless you pass `-Exe`.

The icon is drawn in `crates/rdpguard/icons/*.svg`. After editing it, run `python tools/build-icon.py` to rebuild the ICO. It needs Pillow and Microsoft Edge.

## 💡 Design Decisions / Reliability

- **No RDP allow rule of its own.** RdpGuard enables and narrows the RDP rules Windows already has. It adds a rule only for bans and for SSH.
- **Localhost is always in the list.** To Windows, an empty address list means "everyone", so a restricted scope is never written empty.
- **Restarts are safe.** A window in progress reopens when the service starts. On a normal stop, RDP is narrowed to the "always allowed" list.
- **Lockdown is saved first.** If a rule refuses the change, the service keeps retrying and reports that the lockdown is incomplete.
- **Failed logons are audited.** With automatic banning on, the service turns on Windows' logon-failure auditing when it starts.
- **Your own addresses are not banned.** Private addresses and those in either list are skipped. An IPv6 attacker is banned by its /64 network.
- **The pipe is restricted.** Only SYSTEM and administrators can use it, and release builds check that the service is on the other end.
- **SSH stays at home.** One rule allows the local network and another blocks every other address. Both are written before `sshd` starts.
- **Passwords are not saved.** For remote control only the last host and user are remembered, and a server key must be approved before a password is sent.

## 🚧 Known Limitations

- The whitelist and the "always allowed" list take single IPv4 addresses only. Bans also cover IPv6.
- A fresh install does not apply the default scope by itself. Until you apply a scope or open a window, the RDP rules stay as Windows had them, and list edits are saved but change nothing in the firewall. Turning Remote Desktop on in RdpGuard applies the default scope.
- Every stop of the service, including a reboot or an update, narrows RDP to the "always allowed" list until the service is back. If no scope was applied yet, the rules are not touched.
- Only one window can be active or scheduled at a time.
- Automatic banning needs a source address in the logon event. Events without one are skipped.
- At most 1,000 bans are kept. The oldest temporary bans are dropped first.
- Remote management works from the local network only. From elsewhere, use the Telegram bot.
- Remote management has not yet been tested end to end against a live Windows OpenSSH Server.
- Do not run it beside RdpWatcher or RdpScopeToggler, which rewrite the same rules. The app detects their services and offers to remove them.

## 📜 License & Credits

RdpGuard is released under the [MIT License](LICENSE).

The interface uses [GPUI](https://github.com/zed-industries/zed) from Zed, in copies with right-to-left text fixes from the [Arke](https://github.com/Koimsurai/Arke) project. They are licensed under Apache-2.0. See [third_party/README.md](third_party/README.md).
