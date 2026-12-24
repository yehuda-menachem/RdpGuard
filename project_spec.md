# RdpGuard — project spec

A Rust rewrite of RdpWatcher (C#/WPF). Remote Desktop management and security: time-windowed access through
the Windows Firewall, brute-force banning, RDP server settings, users and connections, a CLI and a Telegram bot.

## Architecture

A single `rdpguard.exe` with three roles:

| Invocation | Role |
|-------|---------|
| `rdpguard.exe` | Native GPUI UI (100% Rust, GPU-rendered), RTL Hebrew / English, tray icon |
| `rdpguard.exe --service` | Windows service (LocalSystem), run by the SCM |
| `rdpguard.exe <command>` | CLI, for example `rdpguard open whitelist 30` |
| `rdpguard.exe relay` | Server side of remote control, started over SSH |

```
UI / CLI ──named pipe \\.\pipe\RdpGuardPipe (SYSTEM+Admins only)──▶ service
UI on another PC ──ssh.exe──▶ sshd ──▶ `rdpguard.exe relay` ──same pipe──▶ service
Telegram ──HTTPS long polling──────────────────────────────────────▶ service
service ──COM HNetCfg.FwPolicy2──▶ Windows Firewall
```

| Crate | Contents |
|-------|-------|
| `crates/rdpguard-core` | everything except the UI: `model`, `store` (JSON), `firewall` (COM), `service` (worker + pipe + install), `sessions` (WTS), `bruteforce` (Event Log 4625), `telegram`, `validate`, `ipc`, `log`, `paths` |
| `crates/rdpguard` | `main.rs` (role dispatch), `cli.rs`, `ui/` (GPUI: `mod.rs` store/IPC/tray, `kit.rs` components, `theme.rs` tokens, `text_input.rs`, one file per screen, `demo.rs` sample data) |
| `third_party/` | patched copies of GPUI from the Arke project (Apache-2.0); see `third_party/README.md` |

## Core principles

- **Firewall:** RdpGuard does not add its own allow rule. It changes `RemoteAddresses`/`Enabled` on the existing inbound RDP rules. A rule matches by the port from the registry, or by the "Remote Desktop" group plus svchost. `127.0.0.1` is always appended, because an empty RemoteAddresses means `*`.
- **Scopes:** CloseRdp (always-on list only), RemoteSystems (`*`), WhiteList, LocalComputers, LocalComputersAndWhiteList. Lockdown disables all the rules.
- **Enforcement:** every 30 s the service compares the RDP rules with what it last wrote (or, in lockdown, checks that none is enabled) and undoes outside changes. A disabled rule outside lockdown is left alone, because it lets nobody in.
- **Tasks:** a chain of open leg → revert leg. The revert leg reads the default at execution time. Newest first, and only `tasks[0]` matters.
- **Restart safety:** the persisted state lives in `scope-state.json`. At startup an in-progress window is re-opened. On a controlled stop, RDP is narrowed to always-on without overwriting the persisted intent. Until a first scope is applied, the rules are not RdpGuard's: list edits, restarts and stops leave them alone.
- **Bans:** a separate block rule (`RdpGuard - Brute-force block`, all protocols). An empty list deletes the rule, because an empty block rule means "block everyone". Local IPs and IPs in the lists are never banned. An IPv6 address is counted and banned as its /64 network; this machine's own /64 is treated as local.
- **Security:** the data folder ACL allows SYSTEM+Admins only. The pipe has the same ACL plus FIRST_PIPE_INSTANCE. In release builds the client checks that the pipe's PID belongs to the service. Telegram only accepts allowed chat ids, drops messages older than 5 minutes, requires `confirm` for `open all` and `lockdown`, and never writes the token to the log.

## UI (GPUI)

- **Design:** looks like Windows 11's own Settings app. Tokens in `ui/theme.rs`, one component per role in `ui/kit.rs`; screens hold no colors or sizes of their own. The rules are in "Design rules" below.
- **RTL:** Arke's patched GPUI fixes glyph order. Our layout handles direction: `kit::row()` reverses in Hebrew, `t(he, en)` wraps Hebrew in RLE…PDF (an RTL base direction), and `TextInput` right-aligns and shifts indices.
- **State:** a global `Store` entity (service, Status, Settings, toasts, dialog). Every pipe call runs on the background executor (`ui::call`), with polling every second.
- **Development:** `RDPGUARD_NO_ELEVATE=1` at build time drops the admin requirement. `RDPGUARD_DEMO=1` runs against sample data. `RDPGUARD_PAGE=<page>` opens a given screen. `RDPGUARD_DEMO_STATE=idle|scheduled|lockdown|exposed|noservice` picks the state of the overview and Open access pages, `RDPGUARD_RDP_TAB=0..3` opens a tab of the RDP settings, `RDPGUARD_DEMO_BANNERS=1` and `RDPGUARD_DEMO_PENDING=1` show the message strips. `tools/screenshot.ps1` renders only the app window (`-Id`, `-Width`, `-Height`, taller than the screen works; `-Park` moves it off-screen, `-Keys "tab enter"` presses keys first). `tools/shoot-all.ps1 -OutDir <dir>` saves every page in both languages and themes from demo mode.

## Design rules

- **Building block:** the setting row (`kit::setting`): icon, name, one line about it, control at the end side. `.card()` frames it, `.link()` leads to a page, `.end()` is a row for `kit::stack` (several of one kind in one card). Pages are `kit::page` + `kit::groups` + `kit::group`.
- **Color:** the accent means "you can act here"; green, amber and red mean a state. One filled accent button per page. Filled red only inside a confirmation dialog. A state also has a shape (`kit::status`), so it reads without color.
- **Surfaces:** frame, page, card, popup. The frame is a flat color and the native title bar is painted to match (`theme::match_title_bar`). No Mica: it takes the wallpaper's hue.
- **Type:** 12 / 14 / 20 / 28, regular and semibold. **Space:** 4 between cards, 8 from heading to card, 24 between groups. Content is at most 960 px wide.
- **Controls:** one from several = `kit::combo`; on/off = `kit::toggle`, with the state in words; views of a page = `kit::tabs`. A table row has one visible action and the rest in `kit::more`. One Save per page, beside the title, lit only when something changed. Validation replaces the row's description (`.err`).
- **Pages:** the sidebar has an overview and three headed parts: Access and protection (Open access, Allowed addresses, Bans), Server (Connections, RDP settings), Program (Remote management, Settings, Health check, Logs). A page's title is its sidebar name (`nav_groups`). A setting lives on the page of its subject; the Settings page holds only the program's own.
- **Overview:** answers "who can get in now?" in a sentence, read from the firewall rules and not from the last request. When the rules disagree it says so, never "closed".
- **Copy:** the user's words (no scope names, no `x.x.x.x`), verbs on buttons, what will happen in descriptions, no em dashes.
- **Contrast:** AA for all text on every surface, both themes; checked by `theme::tests::text_is_readable_in_both_themes`.

### How to improve a design (the method)

1. Photograph every screen, language and theme (`tools/shoot-all.ps1`) before touching anything.
2. Diagnose from the pictures: a ranked table of what is seen, where, why it looks amateur, and the fix (`docs/design/diagnosis.md`).
3. Mock up three directions that differ in kind, on the main screen with real data (`docs/design/directions/`). The owner picks.
4. Tokens, then components, then one screen to a finished level. Only then the other screens, from existing components.
5. Photograph again after every screen, also at the minimum width and with menus and dialogs open. Compare and fix.
6. Contrast, keyboard, tests, clippy, "after" pictures, and the rules written down.

The same method and design, for any project and stack, is written up in the skill `windows-native-design`.

## Data — `%ProgramData%\RdpGuard`

`WhiteList.json`, `AlwaysOnList.json`, `Tasks.json`, `Settings.json`, `Bans.json`, `scope-state.json`, `RemoteAccess.json`,
`Logs\log_*.txt` (10 MB × 30), `service\rdpguard.exe`.

## Build

```powershell
cargo test -p rdpguard-core
cargo build --release -p rdpguard     # → target\release\rdpguard.exe
```

Requires Rust stable and the VS 2022 Build Tools (C++). Running needs Administrator: GPUI's manifest in `third_party/gpui-pre` sets requireAdministrator.

## Changelog

- **1.2.1 (2026-12-24)**: on the Open access page the "Open access" button sits under the choices it sends, on the controls' side, instead of across the page from them. The same for every save button under a group.
  - Allowed addresses: the address and name fields share the whole line, and "Add address" sits under the last line, where the new one appears.
  - The lists are read again on every visit, so the Reload button is gone. "Discard" shows only while there are unsaved changes.
  - Saving one list no longer wipes unsaved changes in the other tab, and a save that failed keeps what was typed.
- **1.2.0, from an access opener to RDP management (2026-12-24)**
  - The home page is now an overview (`ui/home.rs`): the access state, who is signed in, the last RDP connection, Remote Desktop and its port, health, bans and the emergency lockdown. Every row leads to its page. Health and the last connection are read on each visit and then every 5 minutes.
  - Opening access has its own page (`ui/access.rs`, the former home page), together with the normal state and the local range.
  - The sidebar has headings, and scrolls in a short window. Renamed: Signed in → Connections, RDP server → RDP settings, Remote control → Remote management.
  - Automatic banning moved from Settings to a tab of the Bans page.
  - `SettingsPage` is shown in three places (`settings::Part`). Each saves only its own fields over a fresh read, so saving on one page cannot undo a change made on another.
  - RDP settings has four tabs: General, Security, Users, Sessions. Typed values that were not saved survive switching tabs, and a re-read of the same lockout policy no longer wipes them.
- **1.1.6, connection files and history (2026-12-23)**
  - Connection files (`rdpguard-core::rdpfile`): the RDP page writes a ready-made `.rdp` for any user, from the list of allowed users or a typed name. UTF-16 like mstsc's own, with the address, the port when it is not 3389 and the user name. Never a password: Windows can only read a stored one under the account and computer that wrote it. The last address used is kept in `RdpFileAddress.txt`. CLI: `rdp file <path> <address> [user]`.
  - Connection history (`rdpguard-core::history`, request `History`): events 21, 23, 24 and 25 of Windows' LocalSessionManager/Operational log, paired by session into user, address, start, end. Nothing is stored by RdpGuard. The computer's own screen is left out, an end that was never logged stays unknown, 200 newest rows. Shown on the Signed in page. CLI: `history [n]`.
  - `.gitattributes`: GitHub's language bar counts only the Rust files.
- **1.1.5, short explanations (2026-12-23)**: settings that had only a technical name now have one line that says what happens (time limits, connection limit, one session per user, everything shared between the computers, minimum encryption, automatic banning, lockout counter, SSH fingerprint). Clearer lines for the start program, AVC444, keep-alive, licensing, security layer, NLA and the local range. Text only, no change in behavior.
- **1.1.4, more of the same kind (2026-12-23)**: a review of every place that reads settings from Windows and saves them back.
  - RDP page: when an unconfirmed change was undone after 3 minutes, an open page kept showing the undone values, and the next click sent them again (a wrong port, for example). It now reloads when the pending change appears, is confirmed or is undone.
  - RDP page: every save sends all fields, so a second click before the first reply undid the first. A click is now ignored until the reply arrives, and `rdpextras::set` is serialized in the service.
  - RDP page: flipping a switch wiped a limit, program or port that was typed but not saved.
  - `rdpconfig::check`: NLA together with the legacy security layer, when already set by Windows or a policy, no longer blocks changing the port or turning RDP on or off.
  - An invalid address or local range already on disk no longer blocks other edits of the list (CLI) or other settings (Telegram, language). New invalid values are still refused.
- **1.1.3, RDP options on a server (2026-12-23)**: on a Windows Server every switch in the lower part of the RDP page (AVC444, redirection, keep-alive and so on) failed with "Maximum connections must be 1 to 100000". `rdpextras::check` tested all fields on every save, also ones the user did not touch, and the server held a larger connection limit. Now only changed fields are checked, and 999999 (how Windows Server writes "unlimited") is read as no limit.
- **1.1.2, one window per user (2026-12-23)**: every start of the desktop icon opened another copy with its own tray icon, because closing the window only hides it. `tray::claim_instance` now creates the named event `Local\RdpGuardShowWindow`; a second start signals it and exits, and the running copy shows its window (also when minimized: the tray's "Show" did not restore a minimized window before). One UI per Windows session. Demo mode is exempt. A failed tray icon no longer stops the loop that shows the window.
- **1.1.1 (2026-12-23)**: version bump for the release with the new icon. No change in behavior.
- **README (2026-12-23)**: Quick Start now begins with the ready installer from the Releases page; building from source is the second way. The icon script is documented under Development.
- **New app icon, "time window" (2026-12-23)**: the RDP chevrons inside a ring that shows the time left. Replaces the generic monitor (`remote-desktop.ico/.png`, removed).
  - The sources are vector: `crates/rdpguard/icons/rdpguard.svg`, and `rdpguard-small.svg` for 16 to 24 px (thicker ring at the edge, more room for the chevrons).
  - Windows needs an ICO, so `python tools/build-icon.py` (Pillow, Edge) renders `rdpguard.ico` with 9 sizes, 16 to 256. The old file had only 256 px, which Windows scaled down and blurred. Run it after editing an SVG.
  - Used by the exe, the window, the tray, the installer and the README. The older pictures in `docs/design` still show the old icon.
- **Launch fixes (2026-12-23)**:
  - Fresh install: editing a list or the local range before any scope was applied opened RDP to the local network and the whitelist, with no time limit. `firewall::reapply_current` now does nothing until a scope exists, and `revert_for_shutdown` does not narrow rules RdpGuard never changed. Turning Remote Desktop on applies the default scope (`apply_after_enable`).
  - Uninstall: the app said the firewall rules stay as they are, but stopping the service narrows RDP to the always-allowed list. The app and the Windows uninstaller now say so and warn about a lockout.
  - `LICENSE` (MIT) added; the installer also installs it, with GPUI's Apache-2.0 license.
- **README rewrite (2026-12-23)**: written by the rules of [readme-skill](https://github.com/Omer-Dahan/readme-skill), with every claim checked against the code. Pictures are in `docs/screenshots` (demo mode, `tools/shoot-all.ps1`). `cargo test --workspace` needs `RDPGUARD_NO_ELEVATE=1`, otherwise the UI crate's test exe asks for elevation (error 740).
- **Scrolling fix, remote control page, mouse side buttons (2026-12-23)**: UI crate only.
  - Scrolling: after clicking a control (e.g. "Check" at the bottom of the RDP page) the page could not be scrolled away from it. GPUI calls `on_focused_bounds` on every frame while a control has focus, so `kit::reveal` kept pulling the page back. It now acts once per focus move that asks for it (`kit::reveal_focus`: Tab / Shift+Tab, and a new row in the address lists). "Add address" also really focuses the new row now: `Root` used to take the focus back before the row was drawn.
  - The "Remote computer" page is now "Remote control" (שליטה מרחוק), and the Telegram bot's settings moved to it from Settings (`ui/telegram.rs`), with their own Save. `SetSettings` takes the settings whole, so both pages read the current settings again before saving and replace only their own part.
  - The mouse's back / forward buttons walk the visited pages (`History` in `ui/mod.rs`). Ignored while a dialog is open; cleared when switching to another computer.
  - A button that leads to a specific setting on another page marks it: `kit::go(page, Some(Spot))`, and `kit::spot(Spot, el)` around the target. The target is scrolled into view and gets a faint accent ring and tint that fade out in 2.6 s. Targets: local range, automatic banning, whitelist, always-allowed, active bans. "Always allowed" on the home page now opens its own tab (it used to open the whitelist).
- **Design upgrade (2026-12-22)**: every screen rebuilt in the look of Windows 11's Settings; pictures in `docs/design/before` and `docs/design/after`. UI crate only, `rdpguard-core` unchanged.
  - Home opens with the state in a sentence and lists who can connect now, by name. The state comes from the rules (`home::actual`); a mix or missing rules read as "unclear".
  - New components: icons, setting rows, drop-downs and "…" menus with keyboard control. The sidebar has icons and three groups. The theme switch moved from the sidebar to Settings > General.
  - Only the most urgent message strip shows; the rest are folded.
  - Fixed: Hebrew placeholders in the English UI (fixed before the language loaded); the title bar kept the system's theme instead of the app's; the page was cut at the bottom edge; ban reasons were in English; saving time limits was blocked when any one of them was set by Group Policy.
  - Mica and `RDPGUARD_NO_MICA` removed.
- **Polish of remote control and enforcement (2026-12-22)**:
  - An SSH rule error no longer hides the log line and Telegram alert about changed RDP rules, and one RDP rule that refuses the repair no longer stops the others.
  - sshd is set to start automatically only after it has started. Before, a failed start removed the firewall rules but left sshd to come up without them at the next boot.
  - Password field: a click inside a masked non-ASCII letter no longer lands between its bytes, which could crash the UI.
  - Remote page: a server without RdpGuard is now recognized also when its folder is missing, and a failed load no longer shows "Loading…" beside the error.
- **Remote control mode (2026-12-21)**: the UI on one PC controls RdpGuard on a server over SSH, from the home network only. Outside the home, use the Telegram bot.
  - Client (`remote.rs`, `ui/remote.rs`): runs Windows' `ssh.exe`, which starts `rdpguard.exe relay` on the server. Lines are `<id> <json>` both ways over one connection, so slow requests do not hold up others. `Store.link` is the computer every request goes to. `switch_link` bumps `Store.epoch`, which rebuilds all pages and drops late replies, so data of one computer is never shown or saved on the other. A lost connection shows the sign-in page and never falls back to this computer. The service is not needed on the controlling PC.
  - Sign-in: user name + password (kept in memory only, handed to ssh through SSH_ASKPASS = this exe), or an SSH key when the password is empty. The user must be an administrator on the server. The first connection shows the server key's fingerprint, and a changed key gets a strong warning. The password is sent only to an approved key. Saved per user in `%LOCALAPPDATA%\RdpGuard`: `known_hosts`, `remote.json` (last host and user). The key is read with `ssh.exe`, because the `ssh-keyscan` in Windows fails against current servers.
  - Server (`sshd.rs`): the switch on the "Remote control" page (or `rdpguard ssh on|off`) installs and starts Windows' OpenSSH Server. Two firewall rules limit it: an allow rule for the local network range plus IPv6 link-local, and a block rule for every other address, which wins over any other allow rule. They are written before sshd starts, and checked every 30 s. The range must be private. State: `RemoteAccess.json`. Turning it off stops sshd. Uninstalling the RdpGuard service leaves sshd and both rules as they are.
  - In remote mode: the service install/update/uninstall controls and the legacy-service check are hidden (local only). On the Sessions page, View/Control and "Connect with RDP" target the server.
  - Demo: `RDPGUARD_DEMO=1` connects to a relay child process with sample data, through the real connection code.
  - Not verified: a sign-in to a real Windows OpenSSH Server, the capability install, and the two rules on a live firewall (need admin rights and a second computer). Verified: the relay under `cmd /c` as a GUI-subsystem exe, the ssh options, askpass with Windows' OpenSSH, reading a real server's key, and connect / switch / lost connection in demo mode.
- **Core hardening (2026-12-21)**:
  - Enforcement: `firewall::enforce`, run by `service::RuleGuard` every 30 s after a clean tick. It compares against the RemoteAddresses read back after our own write, since Windows rewrites them. A fix is logged each time and alerted on Telegram at most every 10 minutes. A failed write of ours is also retried here. Side effect: after a restart with a window scheduled for later, the steady scope is now restored at once instead of staying closed until that window.
  - Lockdown: the intent is saved before the rules change, one refusing rule no longer stops the others, and tasks are canceled only after the lock attempt. An incomplete lockdown returns an error, sends an alert, shows in the status, and is retried by the enforcement. The handler holds `TICK`, so a leg that is just executing cannot lift it.
  - IPv6 brute force: `validate::ban_target` gives the canonical ban (IPv4 address or IPv6 /64), used for detection, manual bans, unban and the block rule. The Security log cursor now advances past events that have no source address, which were read again on every scan.
  - Not verified on a live machine: these paths need the service running as SYSTEM. Unit tests cover the logic, and that Windows accepts a mixed IPv4/IPv6 list on a detached rule.
- **Keyboard operation** (2026-12-18): Tab / Shift+Tab walk every control (nav, then the page; paint order). Enter / Space activate the focused control (GPUI's keyboard click on any `on_click`). Confirm dialogs: focus starts on Cancel, Tab cycles only between its two buttons, Enter confirms, Esc cancels, focus returns to the control that opened it; the veil now occludes the page. A keyboard-only focus ring in the accent (`focus_visible`): border + 1 px inset on outlined/transparent controls (`kit::ring`), a 2 px outer halo on filled buttons (`kit::ring_on_fill`); text fields turn their border accent on any focus. Central: `kit::tabbable` in `button`/`danger_outline`/`toggle`/`segmented`/nav plus the few page-local clickables, `kit::bind_keys` (actions `FocusNext`/`FocusPrev`/`DialogConfirm`/`DialogCancel`), and `Root` holds a resting focus handle so Tab always has a dispatch path.
- **Installer launch fix (2026-12-18)**: the "Launch RdpGuard" checkbox failed with error 740 ("requires elevation"). Inno runs `postinstall` entries as the original non-elevated user, and rdpguard.exe requires administrator rights. The entry now has `runascurrentuser`.
- **RDP management, stages 2-4 (2026-12-18)**: Core `rdpextras` covers session limits (idle / disconnected / max length, `fInherit*`=0 on RDP-Tcp), end-on-limit, one session per user, max connections, shadow mode, device redirection (clipboard, drives, printers, audio, mic, COM on RDP-Tcp; PnP/USB via policy), start program (`InitialProgram`, an existing .exe only, confirm in the UI), hide last user name, UDP transport, AVC444, keep-alive. Group Policy values win and lock the field. Policy-only values RdpGuard writes are recorded in `OwnedPolicy.json`, so they are not mistaken for a GPO. These changes do not risk a lockout, so they apply directly with no revert window. `accounts`: account lockout policy (`NetUserModalsGet/Set` level 3; refused on a domain controller) and the Remote Desktop Users group, found by SID S-1-5-32-555 (the name is localized); a name to add is resolved first. `sessions::send_message` (WTSSendMessageW). `RestartRdp`. `licensing()` queries the WMI TerminalServices provider through PowerShell on demand (Server only). Helpers in `reg.rs`. IPC: `RdpExtras`, `SetRdpExtras`, `Lockout`, `SetLockout`, `RdpUsers`, `Add/RemoveRdpUser`, `SendMessage`, `RestartRdp`, `Licensing`. CLI: `rdp extras`, `rdp set <field> <value>`, `rdp restart`, `msg`, `lockout`, `rdpusers`, `licensing`. UI: the RDP page gains Sessions, Device redirection, Logon hardening and Performance/service cards (`ui/rdp_extras.rs`). The Sessions page gains a message box (one session or all), View/Control (mstsc /shadow, hidden for your own session) and a test session (mstsc /v:127.0.0.2:port, with a warning on non-server Windows).
- **Audit follow-ups (2026-12-18)**: Telegram: in a group chat (negative id), the sender's user id must also be in `allowed_chat_ids` (`is_authorized(chat, sender, allowed)`); the refusal message names both ids. `/open all` already required `confirm`. Bans are capped at `MAX_BANS` = 1000 (`trim_bans` drops the oldest temporary bans first; permanent bans are kept), so the single block rule stays within Windows limits. The weak-security warning on the RDP page says that without NLA, brute-force blocking may miss the attacker IP. Local-range state detection matches whole entries in the forms Windows stores (`range_forms`: prefix as dotted mask, network address, single IP as host); before, it used a substring test. The pipe already handles each connection on its own thread, so a port change does not block status polling; no change made. Keyboard: Tab onto an off-screen control scrolls the page (`kit::reveal` via `on_focused_bounds` + per-page `ScrollHandle`; refresh deferred with `on_next_frame`). A dialog opened from another dialog's OK gets focus on Cancel again (`Store::dialog_seq`).
- **Security audit fixes (2026-12-18)**: (1) `paths::harden_root_acl` now resets the whole data tree with `TreeSetNamedSecurityInfoW` (`TREE_SEC_INFO_RESET`, owner Administrators). Before, only the root folder was hardened. A non-admin who pre-created `%ProgramData%\RdpGuard\service` before the first install kept ownership of it, and could have replaced the SYSTEM service binary. (2) `firewall::is_rdp_rule` matches allow rules only. Before, a user's own block rule on the RDP port was enabled and given the allow scope, which blocked exactly the addresses that should get in.
- **RDP server settings, stage 1 (2026-12-18)**: new `rdpguard-core::rdpconfig` reads and writes the RDP listener settings: on/off (`fDenyTSConnections`), port (`RDP-Tcp\PortNumber`), NLA (`UserAuthentication`), security layer (`SecurityLayer`) and minimum encryption (`MinEncryptionLevel`). Group Policy values (`SOFTWARE\Policies\Microsoft\Windows NT\Terminal Services`) take precedence over local values and are read-only. A port change moves the matching RDP firewall rules (`firewall::retarget_port`) and restarts TermService, stopping UmRdpService first and starting it again after. If any step fails, the previous settings are restored. **Confirm or revert:** every change is provisional for `CONFIRM_SECS` (180 s). The previous confirmed settings are stored in `RdpPending.json`, so a pending revert survives a service restart or reboot. The service loop reverts when the time runs out; if the revert fails, it retries every 60 s. IPC: `RdpConfig`, `SetRdpConfig`, `ConfirmRdpConfig`; `Status.rdp_pending_until`. CLI: `rdpguard rdp [on|off|port N|nla on|off|security ...|encryption ...|confirm]`. UI: an "RDP server" page (`ui/rdp.rs`) and a global confirm banner. Demo mode: `RDPGUARD_DEMO_PENDING=1`. Deferred: TLS certificate selection, because the private-key ACL for NETWORK SERVICE is needed first.
- **Server 2022 / no-Mica fallback (2026-12-18)**: Mica requires build 22621, and Server 2022 is build 20348. Below that build, `theme::frame()` returns an opaque dark tone and the window opens with an `Opaque` background. Preview the fallback with `RDPGUARD_NO_MICA=1`.
- **Diagnostics row fix** (2026-12-18): in `diag::kv_list` the value was `flex_none`, so a long value (e.g. the persisted scope) squeezed the label to one letter per line. The label now keeps a 110px minimum and the value wraps within up to 65% of the row. Demo data uses `LocalComputersAndWhiteList` to show the long case.
- **Inno Setup installer (2026-12-18)** — `installer/RdpGuard.iss` + `tools/build-installer.ps1` → `dist\RdpGuard-<ver>-setup.exe`. Installs to Program Files, Start-menu shortcut (desktop optional), adds the folder to PATH for the CLI, runs `service install` (optional task, on by default), closes a running UI on upgrade. Uninstall: `service uninstall`, closes the UI, removes the service binary and PATH entry; user data in %ProgramData%\RdpGuard is kept.
- **Banner wrap fix** (2026-12-17): `kit::banner` text column could not shrink, so long text overflowed and pushed the action button (e.g. "Update the service") off the card. The column now has `min_w(0)` and full-width lines that wrap; banner buttons are `flex_none`. Demo hook `RDPGUARD_DEMO_BANNERS=1` shows both service banners.
- **Pipe busy fix** (2026-12-17): the service listens on one pipe instance at a time, so concurrent UI requests sometimes got `All pipe instances are busy (231)`. The client now waits with `WaitNamedPipeW` (1 s) and retries, up to 10 times.
- **Motion** (2026-12-17): GPUI `with_animation`, short and purposeful only. Pages ease in when switched (180 ms fade + 6 px rise). Toasts slide in and fade out over their 4 s life. The confirm dialog fades its veil and lifts its card. While a window is open, a dot breathes and the time-left bar glides (recomputed per frame, 30 fps cap) instead of stepping every second. The Install/Start/Update service buttons show a pulsing dot while busy. Hover stays an instant color step, because GPUI has no style transitions. Helpers: `kit::enter`, `kit::breathe`, `kit::busy_dot`.
- **Parity fixes** (2026-12-17), from the RdpWatcher audit:
  - Store reads retry an IO error (10x50 ms). Only a missing file reads as empty. Task and ban read-modify-write now fails instead of saving over data it could not read, which could drop the revert leg of an open window.
  - Saving settings with a changed default scope applies it at once, with the lockdown and open-window deferrals, from the UI, CLI or Telegram. The UI shows the same warnings as "Save and apply". ApplyDefaultNow and SetSettings are serialized with Open.
  - The UI compares the installed service binary with itself and offers "Update the service". Install retries copying the exe while the old process lets go of it.
  - The legacy services RdpWatcherService and RdpScopeService are detected by exact name (UI banner and service log) and can be removed. Removal is followed by re-applying the current scope.
- **1.1.0 design** (2026-12-17): shell and home refined. The status lamps became one framed strip: an off lamp is a hollow ring, so the state is readable without color. The open-window clock is the only orange element, with a bar for the time left. Apply now and Lock down are now outlined, not filled. Header meta is plain text. Filled buttons change color on hover instead of fading. Banners lost their side stripe. The sidebar footer pairs service health with a light/dark segmented switch. Dates inside Hebrew copy keep LTR order.
- **1.1.0 design: lists, sessions, bans** (2026-12-17): IP inputs stay LTR in Hebrew; lists show the reason for each bad row inline (invalid, duplicate, name with no address), Save is active only when there are changes, Add focuses the new row and long values are clipped. Bans: a manual-ban form with inline validation and a confirmation (the ban is permanent), plus a separate table with a count. Sessions: Log off is no longer a red button on every row, and the user and domain are split. Every empty state explains what will appear there.
- **1.1.0 UI: settings and diagnostics** (2026-12-17): settings sections get a purpose line and dividers; brute-force numbers show units and dim when off; the token box stays LTR, masked, click to edit, with a soft format check; a save bar shows unsaved changes; uninstall moved to a quiet danger zone. Diagnostics opens with a pass/problem verdict, uses dot + word values on hairline rows, and lists one remote address per line.
- **Logs** (2026-12-17): the Logs screen has a Service / App errors switch and a Copy button (copies the filtered lines). Every failed service call from the UI is recorded (request name only, never its arguments) in memory and in `Logs\ui-errors.log` (last 300 lines, trimmed past 1 MB at startup). The service log reader now reads only `log_*` files.
- **1.1.0 fix** (2026-12-17): the service crashed at startup (access violation): COM was closed before the firewall rule objects were released. COM is now not closed per call.
- **1.1.0** (2026-12-17): the UI rewritten from Tauri/HTML to native GPUI, 100% Rust, with Arke's design.
- **1.0.0** (2026-12-17): initial port. Parity with RdpWatcher v4 plus brute-force protection, a session monitor, a CLI and a Telegram bot. Intentional differences are listed in [PORTING.md](PORTING.md).
