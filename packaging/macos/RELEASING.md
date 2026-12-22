# Facet for macOS

Facet packages are for Apple silicon running macOS 12 or later. The build host needs Rust with rustup, Xcode 26 or newer selected via `xcode-select` with Icon Composer and the Metal toolchain, and [uv](https://docs.astral.sh/uv/).

## Build locally

From the repository root, install the Rust standard library notices, run Facet, or build the installer.

```sh
xcrun metal --version || xcodebuild -downloadComponent MetalToolchain
rustup component add rust-docs
cargo run --release -- path/to/model.step
packaging/macos/package.sh
```

Omit the model path to open the file picker. The package script uses the `release` profile and produces an ad hoc signed `target/macos/Facet.app` and a drag-to-install `target/macos/Facet-<version>-arm64.dmg`. Pass `distribution` to the script to use the same fat LTO build as CI. Both profiles include notices under `Contents/Resources`.

Local builds have no update feed by default. To test updates, set both `SPARKLE_FEED_URL` and `SPARKLE_PUBLIC_KEY` when packaging and serve a test feed signed with the matching private key.

## Test Quick Look

Build with `packaging/macos/package.sh` and open the packaged app once so macOS discovers the two extensions. A plain `cargo run` does not bundle them. Check which copy macOS registered with `pluginkit -mAvv -i io.github.timwedde.facet.Preview` and repeat with `Thumbnail` in place of `Preview`.

In Finder, enable **Show icon preview** in icon view, select an STL, STEP, SolidWorks part or assembly file, and press Space. Drag to orbit. For a separate thumbnail check, use a fresh copy of the file to avoid cached results.

```sh
mkdir -p target/thumbnails
qlmanage -t -x -s 512 -o target/thumbnails path/to/model.step
```

macOS may select its own STL provider. SolidWorks thumbnails use the embedded PreviewPNG image. To test independence from referenced parts, copy just the assembly to an empty folder. The Space preview still needs saved display geometry.

Only the interactive preview extension requests a read-only sandbox exception for `/` so assemblies can live anywhere. The SolidWorks reader restricts references to regular sibling `.sldprt` files. macOS privacy controls still apply in protected folders. To verify the exception, preview an assembly that requires external parts with those parts beside it.

## Configure GitHub Actions

Installed copies must be able to download the appcast, DMG, and any delta without signing in. The workflow uses this repository’s GitHub Releases and embeds the feed URL ending in `/releases/latest/download/appcast.xml`.

Under **Settings → Secrets and variables → Actions**, configure these values.

| Kind | Name | Value |
| --- | --- | --- |
| Secret | `MACOS_CERTIFICATE_P12_BASE64` | Base64 of a password-protected Developer ID Application certificate and private key export (`.p12`) |
| Secret | `MACOS_CERTIFICATE_PASSWORD` | Password for the export |
| Secret | `APPLE_NOTARY_KEY_BASE64` | Base64 of an App Store Connect team API private key (`.p8`) |
| Secret | `APPLE_NOTARY_KEY_ID` | App Store Connect key ID |
| Secret | `APPLE_NOTARY_ISSUER_ID` | App Store Connect issuer ID |
| Secret | `SPARKLE_PRIVATE_KEY` | Contents of the private key file exported by Sparkle |
| Variable | `SPARKLE_PUBLIC_KEY` | Matching Sparkle Ed25519 public key |

Encode the Apple files with `base64 -i FILE`. For a new signing key, run `bin/generate_keys --account Facet` from the [Sparkle distribution](https://github.com/sparkle-project/Sparkle/releases). Add `-p` to print the public key or `-x FILE` to export the private key outside the repository. Keep a secure backup for future updates.

## Publish a release

Update the version in `Cargo.toml` and `Cargo.lock`. Review the [changelog](../../CHANGELOG.md), consolidate the unreleased bullets under a dated heading such as `## 0.2.0 — 2026-12-22`, and restore an empty `## Unreleased` above it.

Preview the notes before committing all three files. The workflow requires exactly one dated section for the tag with at least one bullet. It uses that section for both GitHub Releases and Sparkle.

```sh
awk -v version=0.2.0 -f packaging/release-notes.awk CHANGELOG.md
git commit -m "Release v0.2.0" -- Cargo.toml Cargo.lock CHANGELOG.md
git tag v0.2.0
git push origin HEAD v0.2.0
```

The tag starts the macOS workflow. It signs the app and DMG with Developer ID, notarizes and staples the DMG, and signs the Sparkle appcast. When Sparkle produces a delta from the previous stable DMG, the workflow applies it and checks the patched app’s signature before publishing all assets together. The full DMG remains available for every update.
