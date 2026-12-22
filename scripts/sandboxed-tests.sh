#!/usr/bin/env bash
# Runs mms's tests in the App Sandbox, with the entitlements that scripts/pkg-macos.sh gives the app:
#
#   scripts/sandboxed-tests.sh plugin:: sandbox:: ffmpeg::
#
# The arguments go to the tests. Not all of them can pass there: some use folders it has no access to.
set -euo pipefail

cd "$(dirname "$0")/.."
contents=target/sandboxed-tests/mms-tests.app/Contents

[[ -x target/ffmpeg-macos/bin/ffmpeg ]] || scripts/ffmpeg-macos.sh
binary="$(cargo test --no-run --message-format=json 2>/dev/null | sed -n 's/.*"executable":"\([^"]*\/deps\/mms-[^"]*\)".*/\1/p' | tail -n1)"

mkdir -p "$contents/MacOS"
cp "$binary" "$contents/MacOS/mms-tests"
cp target/ffmpeg-macos/bin/ffmpeg target/ffmpeg-macos/bin/ffprobe "$contents/MacOS/"
cat > "$contents/Info.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleExecutable</key><string>mms-tests</string>
  <key>CFBundleIdentifier</key><string>com.gregorlohaus.mms.sandboxed-tests</string>
  <key>CFBundlePackageType</key><string>APPL</string>
</dict>
</plist>
PLIST
for helper in ffmpeg ffprobe; do
  codesign --force --sign - --options runtime --entitlements packaging/macos/helper.entitlements "$contents/MacOS/$helper" 2>/dev/null
done
codesign --force --sign - --options runtime --entitlements packaging/macos/mms.entitlements target/sandboxed-tests/mms-tests.app 2>/dev/null
exec "$contents/MacOS/mms-tests" "$@"
