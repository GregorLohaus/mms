#!/usr/bin/env bash
# Makes a package of mms for this Mac that runs in the App Sandbox, as an app from the App Store has to:
#
#   scripts/pkg-macos.sh
#
# Output: target/pkg/mms-sandbox-<version>.pkg. It is a trial beside the real app: it installs as
# "mms Sandbox" with an identifier, settings and projects folder of its own. The package isn't signed, and
# neither it nor the app can go to the App Store like this, which takes distribution certificates.
#
# packaging/macos/entitlements.csv says what each of the entitlements is for. SIGN names the identity to
# sign with: by default the keychain's Apple Development one, so that macOS remembers from one build to
# the next what it was allowed, or "-" for none.
set -euo pipefail

cd "$(dirname "$0")/.."
if [[ -z "${SIGN:-}" ]]; then
  SIGN="$(security find-identity -v -p codesigning | sed -n 's/^ *[0-9]*) \([0-9A-F]*\) "Apple Development.*/\1/p' | head -n1)"
fi
SIGN="${SIGN:--}"

scripts/bundle-macos.sh

version="$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n1)"
app="target/pkg/root/mms Sandbox.app"
rm -rf target/pkg
mkdir -p target/pkg/root
cp -R target/bundle/mms.app "$app"
plist="$app/Contents/Info.plist"
plutil -replace CFBundleName -string "mms Sandbox" "$plist"
plutil -replace CFBundleDisplayName -string "mms Sandbox" "$plist"
plutil -replace CFBundleIdentifier -string com.gregorlohaus.mms.sandbox "$plist"

# The programs inside take over the app's sandbox, and may ask for nothing else.
for helper in ffmpeg ffprobe; do
  codesign --force --sign "$SIGN" --options runtime --identifier "com.gregorlohaus.mms.sandbox.$helper" --entitlements packaging/macos/helper.entitlements "$app/Contents/MacOS/$helper"
done
codesign --force --sign "$SIGN" --options runtime --entitlements packaging/macos/mms.entitlements "$app"
codesign --verify --strict --deep "$app"

# Not relocatable: the installer would else put it wherever it finds an app with the same identifier.
pkgbuild --analyze --root target/pkg/root target/pkg/components.plist >/dev/null
plutil -replace 0.BundleIsRelocatable -bool NO target/pkg/components.plist
pkgbuild --root target/pkg/root --component-plist target/pkg/components.plist --identifier com.gregorlohaus.mms.sandbox --version "$version" --install-location /Applications "target/pkg/mms-sandbox-$version.pkg"
echo "Built target/pkg/mms-sandbox-$version.pkg"
