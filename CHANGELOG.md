# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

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
