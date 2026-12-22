# AGENTS.md

- Commit as you go.
- Include a concise, user-facing bullet under `## Unreleased` in `CHANGELOG.md` in the same commit as each user-visible change. Group entries under `### Added`, `### Changed`, or `### Fixed` as needed. Skip internal maintenance, refactors, and tests unless they affect users.
- Do not use the README.md file as a development log. It should contain only a brief overview of the app and how to run it, as well as explain its most important features.
- Keep tests minimal. Only add tests for important, complex logic that may drift over time, keep the total number of tests low. Never add tests for trivial things.
- Use `cargo test --locked` and offscreen scenes for routine verification. A deliberate native launch for visual inspection is fine. Before running an automated batch of native launches, tell the user how many times it will open Facet and get their approval, since each launch can steal focus.
- Keep code concise, readable and modular, clean up duplication and inefficiencies in systems you touch when you come across them.

## Cutting a release

If not otherwise specified by the user, cutting a new release bumps the patch version by one.

1. Set the requested version in `Cargo.toml` and update the `facet` package version in `Cargo.lock`.
2. Review and consolidate the unreleased notes. Rename their heading to `## <version> — YYYY-MM-DD` using the release date and add a fresh `## Unreleased` above it.
3. Preview the notes with `awk -v version=0.2.0 -f packaging/release-notes.awk CHANGELOG.md` substituting the new version without the v prefix.
4. Commit all three files and tag that commit `v<version>` (for example, `v0.1.3`).
5. Push the release commit and its tag to `origin`. The tag triggers the macOS release workflow.

Stop after the push succeeds. Do not wait for or monitor the release workflow.
