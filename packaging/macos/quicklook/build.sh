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

types=$(plutil -extract CFBundleDocumentTypes json -o - "$app/Contents/Info.plist" |
    jq -c '[.[].LSItemContentTypes[]]')
bundle_id=$(plutil -extract CFBundleIdentifier raw "$app/Contents/Info.plist")

for kind in Preview Thumbnail; do
    point=com.apple.quicklook.preview
    if [[ "$kind" == Thumbnail ]]; then point=com.apple.quicklook.thumbnail; fi
    bundle="$app/Contents/PlugIns/Facet$kind.appex"
    mkdir -p "$bundle/Contents/MacOS"
    xcrun swiftc -O -application-extension -parse-as-library -target arm64-apple-macos12 \
        -import-objc-header "$src/Model.h" "$src/Model.swift" "$src/Drawing.swift" "$src/$kind.swift" \
        -L "$frameworks" -lfacet -Xlinker -rpath -Xlinker @executable_path/../../../../Frameworks \
        -Xlinker -e -Xlinker _NSExtensionMain -o "$bundle/Contents/MacOS/Facet$kind"
    cat > "$bundle/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0">
<dict>
    <key>CFBundleExecutable</key><string>Facet$kind</string>
    <key>CFBundleIdentifier</key><string>$bundle_id.$kind</string>
    <key>CFBundleName</key><string>Facet $kind</string>
    <key>CFBundlePackageType</key><string>XPC!</string>
    <key>CFBundleVersion</key><string>$version</string>
    <key>CFBundleShortVersionString</key><string>$version</string>
    <key>LSMinimumSystemVersion</key><string>12.0</string>
    <key>NSExtension</key>
    <dict>
        <key>NSExtensionPointIdentifier</key><string>$point</string>
        <key>NSExtensionPrincipalClass</key><string>$kind</string>
        <key>NSExtensionAttributes</key>
        <dict/>
    </dict>
</dict>
</plist>
PLIST
    plutil -insert NSExtension.NSExtensionAttributes.QLSupportedContentTypes -json "$types" "$bundle/Contents/Info.plist"
    codesign "$@" --entitlements "$src/$kind.entitlements" "$bundle"
done
