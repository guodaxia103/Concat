# Repository Guidelines

## Project Structure & Module Organization

Concat is a Rust 2024 Cargo workspace rooted at `src/`. The desktop editor and
Slint UI are in `src/crates/concat`; engine capabilities are split across
crates such as `concat-core`, `concat-media`, `concat-render`, `concat-effects`,
`concat-export`, `concat-doc`, and `concat-import`. Other integrations have
separate crates. Tests live in
`src/crates/*/src` and `src/crates/*/tests`. Assets, models, scripts, docs, and
Android sources are in `assets/`, `models/`, `scripts/`, `docs/`, and
`android-native/`.

KaiPai-specific conversion code belongs under
`src/crates/concat-import/src/kaipai/` and
`src/crates/concat-host/src/kaipai/`. Keep adapter behavior isolated, reuse
native Concat interfaces, and update `docs/kaipai-import.md` when its contract
or regression procedure changes.

## Build, Test, and Development Commands

Use the pinned Rust toolchain in `src/rust-toolchain.toml` (`1.95.0`), plus
FFmpeg 7+ development libraries, CMake, and a C++ compiler. Set `FFMPEG_DIR`
if `pkg-config` cannot find FFmpeg.

```sh
cd src
cargo dev                                      # quick editor build and run
cargo run -p concat                             # normal editor run
cargo build --profile app -p concat             # shipping binary
cargo fmt --check                               # formatting
cargo clippy --all-targets -- -D warnings       # lint checks
cargo test                                      # workspace tests
```

After changing UI text, run `python3 scripts/locales.py` from the repository
root. For model changes, also run `python3 scripts/models.py --check`.

## Coding Style & Naming Conventions

Run rustfmt before committing; the repository uses a 100-column width. Follow
nearby Rust and Slint style, prefer clear small functions, and use `log::info!`,
`log::warn!`, or `log::error!` instead of printing. Use Rust `snake_case` for
functions and modules and `UpperCamelCase` for types. New source files need the
AGPL SPDX header shown in `CONTRIBUTING.md`.

## Testing Guidelines

Add focused unit or integration tests with descriptive names. No fixed coverage
threshold is defined, but behavior changes should have regression tests. Run the
full checks above before a pull request and use targeted commands such as
`cargo test -p concat-import` while iterating.

## Commit & Pull Request Guidelines

Use concise Conventional Commit-style subjects such as `feat(import): ...`,
`fix(editor): ...`, `test(kaipai): ...`, or `docs(kaipai): ...`. Sign every
commit off with `git commit -s`. A pull request should explain the change and
test steps, keep scope focused, complete the checklist in
`.github/PULL_REQUEST_TEMPLATE.md`, and pass CI on a branch rebased on `main`.

## Security & Configuration Tips

Do not commit credentials, local media, generated `target/` output, model
artifacts, or machine-specific FFmpeg paths. Keep local configuration in the
environment and review diffs for file paths or personal data before sharing.
