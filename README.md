# RdpGuard

Time-windowed RDP access control for Windows, written in Rust.

RdpGuard drives the Windows Firewall to control who can reach the RDP port, when, and for how long.
It also bans brute-force sources, monitors sessions, and can be controlled from a CLI or a Telegram bot.

See [project_spec.md](project_spec.md) for the architecture and [PORTING.md](PORTING.md) for how it maps to the original RdpWatcher.

## Build

```powershell
cargo build --release -p rdpguard
```

Run `target\release\rdpguard.exe` as Administrator.
