"""Renders icons/rdpguard*.svg into icons/rdpguard.ico, one image per size Windows asks for.

Run after editing an SVG. Needs Pillow, and Edge as the SVG renderer.
"""
import os, pathlib, subprocess, tempfile
from PIL import Image

ICONS = pathlib.Path(__file__).resolve().parent.parent / "crates/rdpguard/icons"
EDGE = pathlib.Path(os.environ["ProgramFiles(x86)"]) / "Microsoft/Edge/Application/msedge.exe"
SIZES = [16, 20, 24, 32, 40, 48, 64, 128, 256]


def render(size, tmp):
    svg = (ICONS / ("rdpguard-small.svg" if size <= 24 else "rdpguard.svg")).as_uri()
    page, png = tmp / "p.html", tmp / f"{size}.png"
    page.write_text(f'<body style="margin:0"><img src="{svg}" style="display:block;width:{size}px;height:{size}px">')
    # The window is larger than the icon because Edge enforces a minimum window size.
    subprocess.run([EDGE, "--headless", "--disable-gpu", f"--user-data-dir={tmp / 'profile'}",
                    "--force-device-scale-factor=1", "--default-background-color=00000000",
                    "--window-size=600,600", f"--screenshot={png}", page.as_uri()],
                   check=True, capture_output=True, timeout=60)
    with Image.open(png) as im:
        icon = im.convert("RGBA").crop((0, 0, size, size))
    assert icon.getpixel((0, 0))[3] == 0 and icon.getpixel((size // 2, size // 2))[3] == 255, f"bad render at {size}"
    return icon


with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as d:
    images = [render(s, pathlib.Path(d)) for s in SIZES]
out = ICONS / "rdpguard.ico"
images[-1].save(out, sizes=[(s, s) for s in SIZES], append_images=images[:-1])
with Image.open(out) as ico:
    assert ico.info["sizes"] == {(s, s) for s in SIZES}
    for im in images:  # Pillow must keep our renders, not downscale the largest
        assert ico.ico.getimage(im.size).convert("RGBA").tobytes() == im.tobytes(), im.size
print(out, SIZES)
