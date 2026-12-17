#!/bin/bash
set -euo pipefail

cd "$(dirname "$0")/../.."
export CARGO_TARGET_DIR="$PWD/target"
cargo build --release --locked
version="$(cargo pkgid --locked | sed 's/.*[#@]//')"
binary="$CARGO_TARGET_DIR/release/facet"
minimum="$(xcrun vtool -show-build "$binary" | awk '/minos/ {print $2}')"
app="$CARGO_TARGET_DIR/release/Facet.app"
plist="$app/Contents/Info.plist"

rm -rf "$app"
mkdir -p "$app/Contents/"{MacOS,Resources}
install -m 755 "$binary" "$app/Contents/MacOS/facet"
cp packaging/macos/Info.plist "$plist"
plutil -insert CFBundleVersion -string "$version" "$plist"
plutil -insert CFBundleShortVersionString -string "$version" "$plist"
plutil -insert LSMinimumSystemVersion -string "$minimum" "$plist"

icons="$CARGO_TARGET_DIR/release/Facet-icons.plist"
xcrun actool --compile "$app/Contents/Resources" --platform macosx --target-device mac \
    --minimum-deployment-target "$minimum" --app-icon Facet \
    --output-partial-info-plist "$icons" assets/icons/Facet.icon
/usr/libexec/PlistBuddy -c "Merge '$icons'" "$plist"
codesign --force --sign - "$app"
codesign --verify --strict "$app"
printf 'Built %s\n' "$app"
