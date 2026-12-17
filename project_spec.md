# RdpGuard — project spec

A Rust rewrite of RdpWatcher (C#/WPF). Time-windowed RDP access control through the Windows
Firewall, plus brute-force banning, a session monitor, a CLI and a Telegram bot.

## Architecture

A single `rdpguard.exe` with three roles:

| Invocation | Role |
|-------|---------|
| `rdpguard.exe` | Tauri UI (WebView2), RTL Hebrew / English, tray icon |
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
| `crates/rdpguard` | `main.rs` (role dispatch), `gui.rs` (Tauri), `cli.rs`, `ui/` (HTML/CSS/JS without Node) |

## Core principles

- **Firewall:** RdpGuard does not add its own allow rule. It changes `RemoteAddresses`/`Enabled` on the existing inbound RDP rules. A rule matches by the port from the registry, or by the "Remote Desktop" group plus svchost. `127.0.0.1` is always appended, because an empty RemoteAddresses means `*`.
- **Scopes:** CloseRdp (always-on list only), RemoteSystems (`*`), WhiteList, LocalComputers, LocalComputersAndWhiteList. Lockdown disables all the rules.
- **Tasks:** a chain of open leg → revert leg. The revert leg reads the default at execution time. Newest first, and only `tasks[0]` matters.
- **Restart safety:** the persisted state lives in `scope-state.json`. At startup an in-progress window is re-opened. On a controlled stop, RDP is narrowed to always-on without overwriting the persisted intent.
- **Bans:** a separate block rule (`RdpGuard - Brute-force block`, all protocols). An empty list deletes the rule, because an empty block rule means "block everyone". Local IPs and IPs in the lists are never banned.
- **Security:** the data folder ACL allows SYSTEM+Admins only. The pipe has the same ACL plus FIRST_PIPE_INSTANCE. In release builds the client checks that the pipe's PID belongs to the service. Telegram only accepts allowed chat ids, drops messages older than 5 minutes, requires `confirm` for `open all` and `lockdown`, and never writes the token to the log.

## Data — `%ProgramData%\RdpGuard`

`WhiteList.json`, `AlwaysOnList.json`, `Tasks.json`, `Settings.json`, `Bans.json`, `scope-state.json`,
`Logs\log_*.txt` (10 MB × 30), `service\rdpguard.exe`.

## Build

```powershell
cargo test -p rdpguard-core
cargo build --release -p rdpguard     # → target\release\rdpguard.exe
```

Requires Rust stable and the VS 2022 Build Tools (C++). Running needs Administrator (the manifest sets requireAdministrator).

## Changelog

- **1.0.0** (2026-12-17): initial port. Parity with RdpWatcher v4 plus brute-force protection, a session monitor, a CLI and a Telegram bot. Intentional differences are listed in [PORTING.md](PORTING.md).
