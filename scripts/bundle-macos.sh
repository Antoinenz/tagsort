#!/usr/bin/env bash
# Wraps a built tagsort binary in Tagsort.app and zips it.
# Usage: scripts/bundle-macos.sh <binary> <version> <out.zip>
set -euo pipefail
bin="$1" version="$2" out="$3"
work="$(mktemp -d)"
app="$work/Tagsort.app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp "$bin" "$app/Contents/MacOS/tagsort"
# Icon compiled from assets/AppIcon.icon by scripts/build-icon.sh.
here="$(cd "$(dirname "$0")/.." && pwd)"
cp "$here/assets/macos/Assets.car" "$here/assets/macos/AppIcon.icns" "$app/Contents/Resources/"
cat > "$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>Tagsort</string>
  <key>CFBundleDisplayName</key><string>Tagsort</string>
  <key>CFBundleIdentifier</key><string>com.antoinenz.tagsort</string>
  <key>CFBundleExecutable</key><string>tagsort</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleIconFile</key><string>AppIcon</string>
  <key>CFBundleIconName</key><string>AppIcon</string>
  <key>CFBundleShortVersionString</key><string>${version}</string>
  <key>CFBundleVersion</key><string>${version}</string>
  <key>LSMinimumSystemVersion</key><string>11.0</string>
  <key>NSHighResolutionCapable</key><true/>
</dict>
</plist>
PLIST
codesign --force --deep -s - "$app"
ditto -c -k --norsrc --noextattr --noqtn --keepParent "$app" "$out"
rm -rf "$work"
