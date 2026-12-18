#!/bin/bash
set -euo pipefail

app="$1"
version="$2"
profile="$3"
shift 3
src=packaging/macos/quicklook
export MACOSX_DEPLOYMENT_TARGET=12.0 CARGO_TARGET_DIR="$PWD/target"
cargo rustc --locked --profile "$profile" --lib --crate-type cdylib -- \
    -C link-arg=-Wl,-install_name,@rpath/libfacet.dylib
frameworks="$app/Contents/Frameworks"
install -m 755 "target/$profile/libfacet.dylib" "$frameworks/libfacet.dylib"
codesign "$@" "$frameworks/libfacet.dylib"

for kind in Preview Thumbnail; do
    point=com.apple.quicklook.preview
    if [[ "$kind" == Thumbnail ]]; then point=com.apple.quicklook.thumbnail; fi
    bundle="$app/Contents/PlugIns/Facet$kind.appex"
    mkdir -p "$bundle/Contents/MacOS"
    xcrun swiftc -O -application-extension -parse-as-library -target arm64-apple-macos12 \
        -import-objc-header "$src/Step.h" "$src/Model.swift" "$src/$kind.swift" \
        -L "$frameworks" -lfacet -Xlinker -rpath -Xlinker @executable_path/../../../../Frameworks \
        -Xlinker -e -Xlinker _NSExtensionMain -o "$bundle/Contents/MacOS/Facet$kind"
    cat > "$bundle/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0">
<dict>
    <key>CFBundleExecutable</key><string>Facet$kind</string>
    <key>CFBundleIdentifier</key><string>io.github.timwedde.facet.$kind</string>
    <key>CFBundleName</key><string>Facet STEP $kind</string>
    <key>CFBundlePackageType</key><string>XPC!</string>
    <key>CFBundleVersion</key><string>$version</string>
    <key>CFBundleShortVersionString</key><string>$version</string>
    <key>LSMinimumSystemVersion</key><string>12.0</string>
    <key>NSExtension</key>
    <dict>
        <key>NSExtensionPointIdentifier</key><string>$point</string>
        <key>NSExtensionPrincipalClass</key><string>$kind</string>
        <key>NSExtensionAttributes</key>
        <dict>
            <key>QLSupportedContentTypes</key>
            <array>
                <string>org.iso.step</string>
                <string>com.shapr3d.step</string>
                <string>com.shapr3d.stp</string>
                <string>com.johnboiles.step</string>
            </array>
        </dict>
    </dict>
</dict>
</plist>
PLIST
    codesign "$@" --entitlements "$src/sandbox.plist" "$bundle"
done
