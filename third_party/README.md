# Patched upstream crates

`gpui-pre` and `gpui-pre-windows` (0.3.14) are the copies maintained by the Arke project
(https://github.com/Koimsurai/Arke, `third_party/`), i.e. Zed's GPUI with fixes on top — notably
right-to-left (Hebrew) text shaping and layout. They keep their upstream license, Apache-2.0
(`LICENSE-APACHE` in each folder). Only these crates are taken from Arke; no AGPL code from Arke's
own crates is used. The workspace `Cargo.toml` selects them through `[patch.crates-io]`.
