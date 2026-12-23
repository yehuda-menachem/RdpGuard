# PORTING — RdpWatcher (C#) → RdpGuard (Rust)

**End state:** A, a full replacement. This is a standalone binary that does not depend on the original. The seam is a process boundary: the service and the pipe protocol.

## Item correspondence

| C# | Rust |
|---|---|
| `Firewall/RdpController.cs` | `core/src/firewall.rs` (`remote_addresses`, `compute_state` are pure functions) |
| `Services/FilesService.cs` | `core/src/store.rs` |
| `Hosting/Worker.cs` | `service.rs` → `tick`, `restore_on_startup`, `serve` |
| `Hosting/PipeServer.cs` + `Ipc/*` | `service.rs` → `pipe_server`, `handle`; `ipc.rs` |
| `Services/ServiceLifecycleManager.cs` | `service.rs` → `install/uninstall/start/stop/query` (windows-service instead of sc.exe) |
| `Validation/AddressValidation.cs` + `IsValidLocalRange` | `validate.rs` |
| `Diagnostics/*` | `service.rs::diagnostics` + `sessions.rs` |
| `Services/LoggerService.cs`, `LogReaderService.cs` | `log.rs` |
| WPF Views/ViewModels | `crates/rdpguard/src/ui/*` (GPUI) |

## Behavior preserved as-is (including quirks)

- `*` counts as "open" for every scope in the status detection.
- Status is tri-state: null means the rules disagree, or the list is empty.
- An empty WhiteList while the WhiteList scope is active falls back to always-on + localhost.
- Lockdown cancels every task. Editing a list during lockdown keeps the lockdown in place.
- If nothing was saved yet (a fresh install), a re-apply does nothing. (The original fell back to LocalComputersAndWhiteList, which opened RDP because of a list edit.)
- Up to 200 tasks are kept. A corrupt file is moved to quarantine and replaced with an empty one.

## Intentional differences

1. **SkipCountdown always applies the end state (the revert leg).** In the original, skipping a window that had not started yet applied the *open* scope and canceled the revert, so RDP stayed open indefinitely.
2. **Canceling a window that is already open is refused.** It would leave RDP open with no revert. The user is told to use "apply end state now" instead.
3. **Validation moved to the service** (minimum 1 minute, empty whitelist, an existing window, invalid IPs), because the CLI and Telegram also send requests. The UI keeps its own checks for UX.
4. **Protocol:** one request gets one response, instead of a broadcast stream. The UI polls Status every second.
5. **Display time zone:** the system time zone is used. The configurable time zone was removed.
6. **The client verifies the pipe server's identity** (release builds), which the original did not do.
7. **Separate data, service and pipe names** (`RdpGuard*`), at the user's request ("start from scratch"). Do not run both tools at the same time, because both modify the same RDP rules.

## New features

Brute-force protection (4625 → block rule), a session monitor with disconnect/logoff, Telegram notifications for sessions and bans, a full CLI, and a Telegram bot.

## Follow-ups

- An installer (Inno Setup) and a GitHub update check, as in the original.
- Toast notifications on the UI side.
- IPv6 for the lists. The original was IPv4-only, so this was left as-is.

## Verification

- `cargo test -p rdpguard-core`: 37 passed, 1 ignored (reading the Security log needs elevation).
- **Not run:** a differential harness against the C# version. That requires a live firewall and admin rights on both sides. Parity of the scope logic was checked with unit tests that build the same RemoteAddresses strings the C# code builds.
- **Not tested in this session:** a real Telegram API call (no token), the real Security log as SYSTEM, and installing the service (needs admin).
