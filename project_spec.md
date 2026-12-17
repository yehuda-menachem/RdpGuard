# RdpGuard — project spec

A Rust rewrite of RdpWatcher (C#/WPF). Time-windowed RDP access control through the Windows
Firewall, plus brute-force banning, a session monitor, a CLI and a Telegram bot.

## Architecture

A single `rdpguard.exe` with three roles:

| Invocation | Role |
|-------|---------|
| `rdpguard.exe` | Native GPUI UI (100% Rust, GPU-rendered), RTL Hebrew / English, tray icon |
| `rdpguard.exe --service` | Windows service (LocalSystem), run by the SCM |
| `rdpguard.exe <command>` | CLI, for example `rdpguard open whitelist 30` |

```
UI / CLI ──named pipe \\.\pipe\RdpGuardPipe (SYSTEM+Admins only)──▶ service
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
- **Tasks:** a chain of open leg → revert leg. The revert leg reads the default at execution time. Newest first, and only `tasks[0]` matters.
- **Restart safety:** the persisted state lives in `scope-state.json`. At startup an in-progress window is re-opened. On a controlled stop, RDP is narrowed to always-on without overwriting the persisted intent.
- **Bans:** a separate block rule (`RdpGuard - Brute-force block`, all protocols). An empty list deletes the rule, because an empty block rule means "block everyone". Local IPs and IPs in the lists are never banned.
- **Security:** the data folder ACL allows SYSTEM+Admins only. The pipe has the same ACL plus FIRST_PIPE_INSTANCE. In release builds the client checks that the pipe's PID belongs to the service. Telegram only accepts allowed chat ids, drops messages older than 5 minutes, requires `confirm` for `open all` and `lockdown`, and never writes the token to the log.

## UI (GPUI)

- **Design:** design language after Arke (palette, spacing, radii 4/8/12, Segoe UI Variable, Mica, orange accent). Our own code; no AGPL code is copied.
- **RTL:** Arke's patched GPUI fixes glyph order. Our layout handles direction: `kit::row()` reverses in Hebrew, `t(he, en)` wraps Hebrew in RLE…PDF (an RTL base direction), and `TextInput` right-aligns and shifts indices.
- **State:** a global `Store` entity (service, Status, Settings, toasts, dialog). Every pipe call runs on the background executor (`ui::call`), with polling every second.
- **Development:** `RDPGUARD_NO_ELEVATE=1` at build time drops the admin requirement. `RDPGUARD_DEMO=1` runs against sample data. `RDPGUARD_PAGE=<page>` opens a given screen. `tools/screenshot.ps1` renders only the app window.

## Data — `%ProgramData%\RdpGuard`

`WhiteList.json`, `AlwaysOnList.json`, `Tasks.json`, `Settings.json`, `Bans.json`, `scope-state.json`,
`Logs\log_*.txt` (10 MB × 30), `service\rdpguard.exe`.

## Build

```powershell
cargo test -p rdpguard-core
cargo build --release -p rdpguard     # → target\release\rdpguard.exe
```

Requires Rust stable and the VS 2022 Build Tools (C++). Running needs Administrator: GPUI's manifest in `third_party/gpui-pre` sets requireAdministrator.

## Changelog

- **Logs** (2026-12-17): the Logs screen has a Service / App errors switch and a Copy button (copies the filtered lines). Every failed service call from the UI is recorded (request name only, never its arguments) in memory and in `Logs\ui-errors.log` (last 300 lines, trimmed past 1 MB at startup). The service log reader now reads only `log_*` files.
- **1.1.0 design** (2026-12-17): shell and home refined. The status lamps became one framed strip: an off lamp is a hollow ring, so the state is readable without color. The open-window clock is the only orange element, with a bar for the time left. Apply now and Lock down are now outlined, not filled. Header meta is plain text. Filled buttons change color on hover instead of fading. Banners lost their side stripe. The sidebar footer pairs service health with a light/dark segmented switch. Dates inside Hebrew copy keep LTR order.
- **1.1.0 fix** (2026-12-17): the service crashed at startup (access violation): COM was closed before the firewall rule objects were released. COM is now not closed per call.
- **1.1.0** (2026-12-17): the UI rewritten from Tauri/HTML to native GPUI, 100% Rust, with Arke's design.
- **1.0.0** (2026-12-17): initial port. Parity with RdpWatcher v4 plus brute-force protection, a session monitor, a CLI and a Telegram bot. Intentional differences are listed in [PORTING.md](PORTING.md).
# RdpGuard — project spec

A Rust rewrite of RdpWatcher (C#/WPF). Time-windowed RDP access control through the Windows
Firewall, plus brute-force banning, a session monitor, a CLI and a Telegram bot.

## Architecture

A single `rdpguard.exe` with three roles:

| Invocation | Role |
|-------|---------|
| `rdpguard.exe` | Native GPUI UI (100% Rust, GPU-rendered), RTL Hebrew / English, tray icon |
| `rdpguard.exe --service` | Windows service (LocalSystem), run by the SCM |
| `rdpguard.exe <command>` | CLI, for example `rdpguard open whitelist 30` |

```
UI / CLI ──named pipe \\.\pipe\RdpGuardPipe (SYSTEM+Admins only)──▶ service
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
- **Tasks:** a chain of open leg → revert leg. The revert leg reads the default at execution time. Newest first, and only `tasks[0]` matters.
- **Restart safety:** the persisted state lives in `scope-state.json`. At startup an in-progress window is re-opened. On a controlled stop, RDP is narrowed to always-on without overwriting the persisted intent.
- **Bans:** a separate block rule (`RdpGuard - Brute-force block`, all protocols). An empty list deletes the rule, because an empty block rule means "block everyone". Local IPs and IPs in the lists are never banned.
- **Security:** the data folder ACL allows SYSTEM+Admins only. The pipe has the same ACL plus FIRST_PIPE_INSTANCE. In release builds the client checks that the pipe's PID belongs to the service. Telegram only accepts allowed chat ids, drops messages older than 5 minutes, requires `confirm` for `open all` and `lockdown`, and never writes the token to the log.

## UI (GPUI)

- **Design:** design language after Arke (palette, spacing, radii 4/8/12, Segoe UI Variable, Mica, orange accent). Our own code; no AGPL code is copied.
- **RTL:** Arke's patched GPUI fixes glyph order. Our layout handles direction: `kit::row()` reverses in Hebrew, `t(he, en)` wraps Hebrew in RLE…PDF (an RTL base direction), and `TextInput` right-aligns and shifts indices.
- **State:** a global `Store` entity (service, Status, Settings, toasts, dialog). Every pipe call runs on the background executor (`ui::call`), with polling every second.
- **Development:** `RDPGUARD_NO_ELEVATE=1` at build time drops the admin requirement. `RDPGUARD_DEMO=1` runs against sample data. `RDPGUARD_PAGE=<page>` opens a given screen. `tools/screenshot.ps1` renders only the app window.

## Data — `%ProgramData%\RdpGuard`

`WhiteList.json`, `AlwaysOnList.json`, `Tasks.json`, `Settings.json`, `Bans.json`, `scope-state.json`,
`Logs\log_*.txt` (10 MB × 30), `service\rdpguard.exe`.

## Build

```powershell
cargo test -p rdpguard-core
cargo build --release -p rdpguard     # → target\release\rdpguard.exe
```

Requires Rust stable and the VS 2022 Build Tools (C++). Running needs Administrator: GPUI's manifest in `third_party/gpui-pre` sets requireAdministrator.

## Changelog

- **1.1.0 design: lists, sessions, bans** (2026-12-17): IP inputs stay LTR in Hebrew; lists show the reason for each bad row inline (invalid, duplicate, name with no address), Save is active only when there are changes, Add focuses the new row and long values are clipped. Bans: a manual-ban form with inline validation and a confirmation (the ban is permanent), plus a separate table with a count. Sessions: Log off is no longer a red button on every row, and the user and domain are split. Every empty state explains what will appear there.
- **1.1.0 UI: settings and diagnostics** (2026-12-17): settings sections get a purpose line and dividers; brute-force numbers show units and dim when off; the token box stays LTR, masked, click to edit, with a soft format check; a save bar shows unsaved changes; uninstall moved to a quiet danger zone. Diagnostics opens with a pass/problem verdict, uses dot + word values on hairline rows, and lists one remote address per line.
- **1.1.0 fix** (2026-12-17): the service crashed at startup (access violation): COM was closed before the firewall rule objects were released. COM is now not closed per call.
- **1.1.0** (2026-12-17): the UI rewritten from Tauri/HTML to native GPUI, 100% Rust, with Arke's design.
- **1.0.0** (2026-12-17): initial port. Parity with RdpWatcher v4 plus brute-force protection, a session monitor, a CLI and a Telegram bot. Intentional differences are listed in [PORTING.md](PORTING.md).
