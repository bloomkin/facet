#!/bin/bash
set -euo pipefail

sparkle_bin="$1"
dmg="$2"
download_prefix="$3"
version="$4"
previous_dmg="${5:-}"
: "${SPARKLE_PRIVATE_KEY:?Set the Sparkle private key}"

# Refuse to publish a feed the bundled app cannot verify.
public_key="$(swift - <<'SWIFT'
import CryptoKit
import Foundation

guard let secret = ProcessInfo.processInfo.environment["SPARKLE_PRIVATE_KEY"],
      let seed = Data(base64Encoded: secret.trimmingCharacters(in: .whitespacesAndNewlines)),
      let key = try? Curve25519.Signing.PrivateKey(rawRepresentation: seed) else {
    FileHandle.standardError.write(Data("Invalid Sparkle private key\n".utf8))
    exit(1)
}
print(key.publicKey.rawRepresentation.base64EncodedString())
SWIFT
)"
if [[ "$public_key" != "${SPARKLE_PUBLIC_KEY:?Set the Sparkle public key}" ]]; then
    echo "The Sparkle signing key does not match the public key in the app." >&2
    exit 1
fi

appcast_dir="$(dirname "$dmg")"
maximum_deltas=0
if [[ -n "$previous_dmg" ]]; then
    cp "$previous_dmg" "$appcast_dir/"
    maximum_deltas=1
fi
rm -f "$appcast_dir/appcast.xml"
printf '%s\n' "$SPARKLE_PRIVATE_KEY" | "$sparkle_bin/generate_appcast" \
    --ed-key-file - --versions "$version" --maximum-versions 1 \
    --maximum-deltas "$maximum_deltas" --embed-release-notes \
    --download-url-prefix "$download_prefix/" "$appcast_dir"
test -s "$appcast_dir/appcast.xml"

shopt -s nullglob
deltas=("$appcast_dir/"*.delta)
if (( ${#deltas[@]} > 1 )); then
    echo "Expected at most one Sparkle delta."
    exit 1
fi
if (( ${#deltas[@]} == 1 )); then
    check_dir="$(mktemp -d "${TMPDIR:-/tmp}/facet-delta.XXXXXX")"
    mount="$check_dir/previous"
    # Before attach succeeds only remove empty directories. Never recurse
    # into the mounted image if detaching it fails.
    trap 'rmdir "$mount" "$check_dir"' EXIT
    mkdir "$mount"
    hdiutil attach -nobrowse -readonly -mountpoint "$mount" "$previous_dmg"
    trap 'hdiutil detach "$mount" >/dev/null && rm -rf "$check_dir"' EXIT

    "$sparkle_bin/BinaryDelta" apply "$mount/Facet.app" "$check_dir/Facet.app" "${deltas[0]}"
    codesign --verify --deep --strict "$check_dir/Facet.app"
fi
