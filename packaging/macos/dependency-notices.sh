#!/bin/bash
set -euo pipefail

output="$1"
resources="$2"
packaging_dir="$(dirname "$0")"
target=aarch64-apple-darwin
about_version=0.9.3
about_sha256=45520df8680978a6e7c4023ace0e3f311c73efc208cd68e5a7f4ed4822fa0349
about_name="cargo-about-$about_version-$target"
archive="$output/$about_name.tar.gz"
rust_copyright="$(rustc --print sysroot)/share/doc/rust/COPYRIGHT-library.html"

if [[ ! -s "$rust_copyright" ]]; then
    echo "Install the Rust standard library notices with rustup component add rust-docs." >&2
    exit 1
fi

if [[ ! -f "$archive" ]]; then
    curl --fail --location --silent --show-error --retry 3 \
        "https://github.com/EmbarkStudios/cargo-about/releases/download/$about_version/$about_name.tar.gz" \
        --output "$archive.partial"
    mv "$archive.partial" "$archive"
fi
printf '%s  %s\n' "$about_sha256" "$archive" | shasum -a 256 --check
tar -xzf "$archive" -C "$output" "$about_name/cargo-about"
"$output/$about_name/cargo-about" about generate --locked --fail --target "$target" \
    --config "$packaging_dir/about.toml" "$packaging_dir/dependency-notices.hbs" \
    --output-file "$resources/Rust-dependency-notices.txt"

metadata=$(cargo metadata --locked --format-version 1 --filter-platform "$target")
crate_dir() {
    python3 -c 'import json, pathlib, sys
print(next(pathlib.Path(p["manifest_path"]).parent for p in json.load(sys.stdin)["packages"] if p["name"] == sys.argv[1]))' "$1" <<<"$metadata"
}

# The sys crate bundles jemalloc under its own license.
cp "$(crate_dir tikv-jemalloc-sys)/jemalloc/COPYING" "$resources/jemalloc-LICENSE.txt"
rune_dir="$(crate_dir rune)"
rune_root="$rune_dir/../.."
cp "$rune_root/LICENSE" "$resources/Rune-LICENSE.txt"
cp "$rune_dir/assets/Inter-LICENSE.txt" "$resources/"
cp "$rune_root/THIRD_PARTY_NOTICES.md" "$resources/Rune-THIRD-PARTY-NOTICES.md"
cp "$rust_copyright" "$resources/Rust-standard-library-COPYRIGHT.html"

# cargo-about skips the unpublished SolidWorks reader crates.
reader="$(crate_dir sldw-read)/../.."
cp "$reader/NOTICE.md" "$resources/solidworks-dll-NOTICE.md"
cp "$reader/LICENSE.md" "$resources/solidworks-dll-LGPL-3.0.txt"
cp "$(dirname "$rust_copyright")/licenses/GPL-3.0-or-later.txt" "$resources/"

# Cadrum links OCCT statically, outside the Cargo dependency graph.
occt="${OCCT_ROOT:-$PWD/target/occt-8_0_2_rev0-aarch64_apple_darwin}/share/doc/opencascade"
cp "$occt/LICENSE_LGPL_21.txt" "$occt/OCCT_LGPL_EXCEPTION.txt" "$resources/"
cp "$packaging_dir/OpenCASCADE.txt" "$resources/"
