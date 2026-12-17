# Patched upstream crates

`gpui-pre` and `gpui-pre-windows` (0.3.14) are the copies maintained by the Arke project
(https://github.com/Koimsurai/Arke, `third_party/`), i.e. Zed's GPUI with fixes on top — notably
right-to-left (Hebrew) text shaping and layout. They keep their upstream license, Apache-2.0
(`LICENSE-APACHE` in each folder). Only these crates are taken from Arke; no AGPL code from Arke's
own crates is used. The workspace `Cargo.toml` selects them through `[patch.crates-io]`.

## RdpGuard's own change

- `gpui-pre/resources/windows/gpui.manifest.xml`: `requireAdministrator` instead of `asInvoker`.
  GPUI always embeds this manifest (gpui-pre-platform forces its `windows-manifest` feature), so it
  is the executable's manifest; RdpGuard needs elevation for the firewall, the SCM and the
  admin-only pipe. A second manifest from our own build script would be a duplicate resource.
- `gpui-pre/build.rs`: `RDPGUARD_NO_ELEVATE=1` at build time embeds an `asInvoker` copy instead
  (development only: screenshots and unelevated runs). Never set it for a shipped build.
