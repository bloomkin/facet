#!/bin/bash
set -euo pipefail

cd "$(dirname "$0")/../.."

profile="${1:-release}"
if [[ $# -gt 1 || ( "$profile" != release && "$profile" != distribution ) ]]; then
    echo "Usage: $0 [release|distribution]" >&2
    exit 2
fi

if [[ "$(uname -s):$(uname -m)" != "Darwin:arm64" ]]; then
    echo "Packaging requires an Apple Silicon Mac." >&2
    exit 1
fi

output="$PWD/target/macos"
version="$(cargo pkgid --locked | sed 's/.*[#@]//')"
app="$output/Facet.app"
dmg="$output/Facet-$version-arm64.dmg"
sparkle_version=2.10.1
sparkle_sha256=1a856d2a9edb8e628de88121d7be04cf0e2167f8641650b78fca00b14244cf27
sparkle_dir="$output/sparkle-$sparkle_version"
sign_identity=${MACOS_SIGN_IDENTITY:--}

if [[ -n "${SPARKLE_FEED_URL:-}" || -n "${SPARKLE_PUBLIC_KEY:-}" ]]; then
    : "${SPARKLE_FEED_URL:?Set the Sparkle appcast URL}"
    : "${SPARKLE_PUBLIC_KEY:?Set the Sparkle public key}"
fi
if [[ "$sign_identity" != "-" ]]; then
    : "${SPARKLE_FEED_URL:?Release bundles require an appcast URL}"
    : "${SPARKLE_PUBLIC_KEY:?Release bundles require the Sparkle public key}"
fi

mkdir -p "$sparkle_dir"
archive="$sparkle_dir/Sparkle-$sparkle_version.tar.xz"
if [[ ! -f "$archive" ]]; then
    curl --fail --location --silent --show-error --retry 3 \
        "https://github.com/sparkle-project/Sparkle/releases/download/$sparkle_version/Sparkle-$sparkle_version.tar.xz" \
        --output "$archive.partial"
    mv "$archive.partial" "$archive"
fi
printf '%s  %s\n' "$sparkle_sha256" "$archive" | shasum -a 256 --check
# Keep the verified archive, but never mix files from different extractions.
sparkle_dir="$sparkle_dir/extracted"
rm -rf "$sparkle_dir"
mkdir "$sparkle_dir"
tar -xf "$archive" -C "$sparkle_dir"

MACOSX_DEPLOYMENT_TARGET=12.0 CARGO_TARGET_DIR="$PWD/target" cargo build --locked --profile "$profile"

rm -rf "$app"
mkdir -p "$app/Contents/"{MacOS,Resources,Frameworks}
install -m 755 "target/$profile/facet" "$app/Contents/MacOS/facet"
cp "$sparkle_dir/LICENSE" "$app/Contents/Resources/Sparkle-LICENSE.txt"
packaging/macos/dependency-notices.sh "$output" "$app/Contents/Resources"
plist="$app/Contents/Info.plist"
cp packaging/macos/Info.plist "$plist"
icons="$output/Facet-icons.plist"
xcrun actool --compile "$app/Contents/Resources" --platform macosx --target-device mac \
    --minimum-deployment-target 12.0 --app-icon Facet \
    --output-partial-info-plist "$icons" assets/icons/Facet.icon
/usr/libexec/PlistBuddy -c "Merge '$icons'" "$plist"
plutil -insert CFBundleVersion -string "$version" "$plist"
plutil -insert CFBundleShortVersionString -string "$version" "$plist"
if [[ -n "${SPARKLE_FEED_URL:-}" ]]; then
    plutil -insert SUFeedURL -string "$SPARKLE_FEED_URL" "$plist"
    plutil -insert SUPublicEDKey -string "$SPARKLE_PUBLIC_KEY" "$plist"
fi

framework="$app/Contents/Frameworks/Sparkle.framework"
ditto "$sparkle_dir/Sparkle.framework" "$framework"
sparkle="$framework/Versions/Current"
# Facet is not sandboxed and uses Sparkle's default in-process services.
rm -rf "$framework/XPCServices" "$sparkle/XPCServices"

sign_flags=(--force --sign "$sign_identity")
app_flags=("${sign_flags[@]}")
if [[ "$sign_identity" != "-" ]]; then
    sign_flags+=(--timestamp --keychain "${MACOS_SIGN_KEYCHAIN:?Set the signing keychain path}")
    # Ad hoc signatures have no team ID for the hardened runtime's library validation.
    app_flags=("${sign_flags[@]}" --options runtime)
fi
bash packaging/macos/quicklook/build.sh "$app" "$version" "$profile" "${app_flags[@]}"
for component in "$sparkle/Autoupdate" "$sparkle/Updater.app" "$framework" "$app"; do
    codesign "${app_flags[@]}" "$component"
done
codesign --verify --deep --strict "$app"

background_2x="$PWD/packaging/macos/background@2x.png"
sips -z 320 560 "$background_2x" --out "$output/background.png"
tiffutil -cathidpicheck "$output/background.png" "$background_2x" -out "$output/background.tiff"

rm -f "$dmg"
uvx --from dmgbuild==2.0.0 dmgbuild -s packaging/macos/dmg.py \
    -D "app=$app" -D "background=$output/background.tiff" "Facet" "$dmg"

if [[ "$sign_identity" != "-" ]]; then
    codesign "${sign_flags[@]}" "$dmg"
    codesign --verify --strict "$dmg"
fi
if [[ -n "${GITHUB_OUTPUT:-}" ]]; then
    printf 'dmg=%s\nsparkle_bin=%s\n' "$dmg" "$sparkle_dir/bin" >> "$GITHUB_OUTPUT"
fi
printf 'Built %s\n' "$dmg"
