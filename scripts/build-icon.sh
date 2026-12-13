#!/usr/bin/env bash
# Compiles assets/AppIcon.icon (Icon Composer, the source of truth) into:
#   assets/macos/Assets.car + AppIcon.icns  (bundled into Tagsort.app)
#   assets/icon-256.png                     (window icon on Windows/Linux, About window)
#   assets/icon.ico                         (Windows .exe icon)
# Needs Xcode (actool). Run it after changing the icon and commit the results.
set -euo pipefail
cd "$(dirname "$0")/.."
work="$(mktemp -d)"
mkdir -p assets/macos
xcrun actool assets/AppIcon.icon --compile "$work" --platform macosx \
    --minimum-deployment-target 11.0 --app-icon AppIcon \
    --output-partial-info-plist "$work/partial.plist" >/dev/null
cp "$work/Assets.car" "$work/AppIcon.icns" assets/macos/
iconutil -c iconset "$work/AppIcon.icns" -o "$work/AppIcon.iconset"
cp "$work/AppIcon.iconset/icon_128x128@2x.png" assets/icon-256.png
python3 - "$work/AppIcon.iconset" assets/icon.ico <<'PY'
import struct, sys, os
src, out = sys.argv[1], sys.argv[2]
files = [(16, "icon_16x16.png"), (32, "icon_16x16@2x.png"),
         (128, "icon_128x128.png"), (256, "icon_128x128@2x.png")]
datas = [(size, open(os.path.join(src, f), "rb").read()) for size, f in files]
header = struct.pack("<HHH", 0, 1, len(datas))
offset = 6 + 16 * len(datas)
entries, blobs = b"", b""
for size, d in datas:
    b = size if size < 256 else 0
    entries += struct.pack("<BBBBHHII", b, b, 0, 0, 1, 32, len(d), offset + len(blobs))
    blobs += d
open(out, "wb").write(header + entries + blobs)
PY
rm -rf "$work"
echo "icon assets updated"
