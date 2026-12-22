# RdpGuard

Time-windowed RDP access control for Windows, written in 100% Rust, with a native GPU-rendered UI (GPUI) in Hebrew and English.

RdpGuard drives the Windows Firewall to control who can reach the RDP port, when, and for how long.
It also bans brute-force sources, monitors sessions, and can be controlled from a CLI or a Telegram bot.
The same UI can control RdpGuard on another computer in the home network, over SSH.

See [project_spec.md](project_spec.md) for the architecture and [PORTING.md](PORTING.md) for how it maps to the original RdpWatcher.

## Build

```powershell
cargo build --release -p rdpguard
```

Run `target\release\rdpguard.exe` as Administrator.

## Development

```powershell
$env:RDPGUARD_NO_ELEVATE=1; cargo build -p rdpguard      # unelevated dev build
$env:RDPGUARD_DEMO=1; .\target\debug\rdpguard.exe        # UI against sample data, no service
```

Third-party: `third_party/` holds Apache-2.0 copies of GPUI patched by the Arke project (see its README).
