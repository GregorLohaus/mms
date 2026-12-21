#!/usr/bin/env bash
# Builds mms, wraps it in mms.app with its icon, signs it ad hoc and zips it:
#
#   scripts/bundle-macos.sh
#
# Output: target/bundle/mms.app and target/bundle/mms-<version>-macos-<arch>.zip, with the version
# in Cargo.toml. resvg (brew install resvg) draws the icon from assets/mms.svg.
set -euo pipefail

cd "$(dirname "$0")/.."

version="$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n1)"
contents=target/bundle/mms.app/Contents
iconset=target/bundle/mms.iconset

cargo build --release --locked

rm -rf target/bundle
mkdir -p "$contents/MacOS" "$contents/Resources" "$iconset"
cp target/release/mms "$contents/MacOS/mms"

# No small sizes: macOS 26 puts a frame around those, but none around a large one it scales down itself.
for size in 128 256 512; do
  resvg -w "$size" -h "$size" assets/mms.svg "$iconset/icon_${size}x${size}.png"
  resvg -w $((size * 2)) -h $((size * 2)) assets/mms.svg "$iconset/icon_${size}x${size}@2x.png"
done
iconutil -c icns "$iconset" -o "$contents/Resources/mms.icns"

cat > "$contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>mms</string>
  <key>CFBundleDisplayName</key><string>mms</string>
  <key>CFBundleExecutable</key><string>mms</string>
  <key>CFBundleIconFile</key><string>mms</string>
  <key>CFBundleIdentifier</key><string>com.gregorlohaus.mms</string>
  <key>CFBundleInfoDictionaryVersion</key><string>6.0</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$version</string>
  <key>CFBundleVersion</key><string>$version</string>
  <key>LSApplicationCategoryType</key><string>public.app-category.music</string>
  <key>LSMinimumSystemVersion</key><string>11.0</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>NSLocalNetworkUsageDescription</key><string>To connect directly with people in your session who are on the same network.</string>
  <key>NSAudioCaptureUsageDescription</key><string>To record what other programs play into a track whose input is System Audio.</string>
  <key>NSMicrophoneUsageDescription</key><string>To record and monitor the audio input on tracks that take from it, and for plugins that use the microphone.</string>
  <key>NSSupportsAutomaticGraphicsSwitching</key><true/>
</dict>
</plist>
PLIST

# Apple Silicon runs no unsigned code; an ad-hoc signature is enough to start.
codesign --force --sign - target/bundle/mms.app

zip="target/bundle/mms-$version-macos-$(uname -m).zip"
ditto -c -k --keepParent target/bundle/mms.app "$zip"
echo "Built $zip"
