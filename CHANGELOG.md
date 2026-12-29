# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [1.1.0] - 2026-12-29

### Added

- Edit mode with multi-page selection in the previews: `Shift`+click for a range, `Ctrl/Cmd`+click for single pages
- Delete (after a confirmation), rotate, and duplicate the selected pages
- Reorder pages by dragging their previews
- Insert another PDF, JPEG/PNG images, or a blank page
- Extract the selected pages to a separate PDF
- Create a new PDF from images
- Multi-step undo and redo
- Saving edited files: overwrite the original or save under a new name
- Warning about unsaved changes when closing the app or opening another file

### Changed

- The app is now described as a PDF viewer with basic editing (README, package metadata, desktop entry, About window)
- Credits in the About window and README: from this release the app is also written by Claude (Claude Code), not only OpenCode

## [1.0.3] - 2026-12-29

### Changed

- Dependencies: `eframe`/`egui` 0.38.0 → 0.38.1

### Security

- Updated `zbus` to 5.19.1 (RUSTSEC-2026-0724)

## [1.0.2] - 2026-12-16

### Changed

- Dependencies: `eframe`/`egui` 0.31 → 0.38 and `rfd` 0.15 → 0.18, with the code migrated to the new egui API (`eframe::App::ui`, unified `egui::Panel`, `egui::MenuBar`, `FontsView`, `TextureHandle::resolution_vec2`, `InputState::smooth_scroll_delta`)
- Release workflow now runs `cargo test` before building, so a failing test blocks the GitHub release

## [1.0.1] - 2026-12-16

### Added

- GitHub Actions CI: `cargo fmt --check`, `cargo clippy -D warnings`, and release build + tests on Linux, macOS, and Windows
- GitHub Actions release workflow: builds and packages binaries with Pdfium and licenses for all platforms on `v*` tags, publishes a GitHub release
- GitHub Actions audit workflow: `cargo-deny` (advisories + licenses) on changes and weekly
- GitHub Actions typos workflow
- Dependabot updates for Cargo dependencies and GitHub Actions
- `deny.toml` and `_typos.toml` configuration files

### Changed

- Codebase is now Clippy-clean with `-D warnings`: `Arc<Pdfium>` replaced by `Rc<Pdfium>`, `chunks_exact` by `as_chunks`, `map_or(true, ..)` by `is_none_or(..)`, and the thumbnail aspect constant uses `std::f32::consts::FRAC_1_SQRT_2`

## [1.0.0] - 2026-12-16

### Added

- PDF viewing powered by Pdfium (`pdfium-render`), loaded dynamically at runtime
- Open documents via file dialog, command-line argument, or `Ctrl/Cmd+O`
- Recent files list, with configurable limit and option to remember the last folder
- Page navigation: previous/next page and jump to page
- Zoom: fit width, fit page, manual zoom in/out, `Ctrl/Cmd +/-/0`
- Keyboard shortcuts: Left/Right and PageUp/PageDown for navigation
- Printing support
- Settings and window state persisted between runs
- Built-in third-party license viewer (Rust crates from `Cargo.lock` plus Pdfium notices from `licenses/`)
- Cross-platform support: Linux, macOS, and Windows
- Makefile with dependency setup, Pdfium download, build, run, and install/uninstall targets
- Linux install target: app to `/usr/local/bin`, `libpdfium.so` to `/usr/local/lib` (with `ldconfig`), and a desktop entry for the application menu
