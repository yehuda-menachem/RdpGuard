#!/bin/sh
# Renders the three mock-ups to PNG with headless Edge.
D=$(cygpath -m "$(cd "$(dirname "$0")" && pwd)")
for f in a-windows b-console c-state; do
"/c/Program Files (x86)/Microsoft/Edge/Application/msedge.exe" --headless=new --user-data-dir="$TEMP/rg-$f" --allow-file-access-from-files --hide-scrollbars --window-size=2164,776 --virtual-time-budget=6000 --screenshot="$D/$f.png" "file:///$D/$f.html" >/dev/null 2>&1 &
done; wait
