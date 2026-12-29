# pdf-viewer

Simple cross-platform PDF viewer with basic editing, written in Rust (`eframe/egui` + `pdfium-render`).

## Features

- Open a PDF via dialog, CLI arg, or `Ctrl/Cmd+O`
- Previous/next page, page jump
- Fit width / fit page / manual zoom
- Keyboard: Left/Right or PageUp/PageDown, `Ctrl/Cmd +/-/0`
- Create a PDF from JPEG and PNG images (`File` → `New PDF from images…`)
- Edit pages, see [Editing](#editing)
- Runs on Linux, macOS, and Windows (same codebase)

## Editing

Turn on `Edit` → `Edit mode`, then select pages in the preview panel: click for one page, `Shift`+click for a range, `Ctrl/Cmd`+click to add or remove single pages.

- Delete, rotate, or duplicate the selected pages
- Drag previews to reorder pages (`Escape` cancels)
- Insert another PDF, images (JPEG, PNG), or a blank page
- Extract the selected pages to a separate PDF
- Undo and redo multiple steps

The file on disk does not change until you save. Saving asks whether to overwrite the file or save under a new name.

Shortcuts: `Delete`, undo `Ctrl/Cmd+Z`, redo `Ctrl/Cmd+Shift+Z` or `Ctrl/Cmd+Y`, save `Ctrl/Cmd+S`.

## Quick start (Linux x64)

If Pdfium is already extracted in this working copy (`lib/libpdfium.so`):

```bash
make deps-ubuntu        # system build packages (Ubuntu/Debian)
make install-rust-unix  # Rust via rustup
source "$HOME/.cargo/env"
make build
make run PDF=/path/to/file.pdf
```

## Prerequisites

### 1) Rust toolchain

Install Rust via rustup (Linux/macOS):

```bash
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
source "$HOME/.cargo/env"
```

Windows (PowerShell, install rustup from https://rustup.rs first) or:

```powershell
winget install Rustlang.Rustup
```

Verify:

```bash
cargo --version
rustc --version
```

### 2) System build dependencies (Linux only)

`eframe` (glutin/winit) needs common X11/Wayland dev packages. On Debian/Ubuntu:

```bash
sudo apt-get update
sudo apt-get install -y \
  build-essential pkg-config \
  libclang-dev \
  libxkbcommon-dev libwayland-dev \
  libx11-dev libxcursor-dev libxrandr-dev libxi-dev \
  libgl1-mesa-dev libegl1-mesa-dev \
  libfontconfig1-dev
```

(Other distros: install the equivalent `libxkbcommon`, `wayland`, `X11`, `mesa`, `fontconfig` dev packages. Or run `make deps-ubuntu`.)

macOS: Xcode Command Line Tools (`xcode-select --install`).  
Windows: Visual Studio Build Tools (C++ workload) / MSVC toolchain.

## Installing Pdfium

The app uses `pdfium-render` in dynamic-link mode, so the Pdfium shared library must be available at runtime (it is loaded when the app starts, not linked at build time).

At runtime the app looks for it in this order:

1. `PDFIUM_DYNAMIC_LIB_PATH` (file or directory)
2. Next to the built executable
3. Current working directory
4. System library path

The library is the only Pdfium artifact needed to run; the headers in `include/` are only useful if you build Pdfium-dependent C/C++ code yourself.

### Linux (x64)

A downloaded Pdfium package is already extracted in this working copy (`lib/libpdfium.so`, headers in `include/`, notices in `licenses/`). If it is missing, fetch it:

```bash
make pdfium-linux-x64
# equivalent to:
curl -L -o pdfium.tgz \
  https://github.com/bblanchon/pdfium-binaries/releases/latest/download/pdfium-linux-x64.tgz
tar -xzf pdfium.tgz && rm pdfium.tgz
# library is at ./lib/libpdfium.so
```

Then point the app at it (or let the Makefile do it):

```bash
export PDFIUM_DYNAMIC_LIB_PATH="$PWD/lib"
```

### macOS

```bash
# Apple Silicon:
make pdfium-macos-arm64
# Intel:
make pdfium-macos-x64

# equivalent manual download, e.g. Apple Silicon:
curl -L -o pdfium.tgz https://github.com/bblanchon/pdfium-binaries/releases/latest/download/pdfium-mac-arm64.tgz
tar -xzf pdfium.tgz && rm pdfium.tgz
export PDFIUM_DYNAMIC_LIB_PATH="$PWD/lib"
```

### Windows (PowerShell)

```powershell
Invoke-WebRequest -Uri https://github.com/bblanchon/pdfium-binaries/releases/latest/download/pdfium-win-x64.tgz -OutFile pdfium.tgz
tar -xzf pdfium.tgz
$env:PDFIUM_DYNAMIC_LIB_PATH = "$PWD\bin"   # contains pdfium.dll
```

> Alternatively, copy `libpdfium.so` / `libpdfium.dylib` / `pdfium.dll` next to the built executable.

The binaries come from https://github.com/bblanchon/pdfium-binaries (Pdfium is BSD-3-Clause; its third-party notices are in `licenses/`).

## Build

```bash
cargo build --release
```

or via the Makefile:

```bash
make build      # same as cargo build --release
make check      # cargo check
make fmt        # cargo fmt
make clean      # cargo clean
```

Binary: `target/release/pdf-viewer` (or `pdf-viewer.exe` on Windows).

## Run

```bash
# with dialog
cargo run --release

# open a file directly
cargo run --release -- /path/to/file.pdf

# if pdfium is not in a default location
PDFIUM_DYNAMIC_LIB_PATH=/path/to/pdfium/lib cargo run --release -- /path/to/file.pdf
```

With the Makefile (sets `PDFIUM_DYNAMIC_LIB_PATH` automatically):

```bash
make run                          # file dialog
make run PDF=/path/to/file.pdf     # open a file
make run-pdf PDF=/path/to/file.pdf # same, explicit target
```

## Cross-platform notes

- The code is platform-agnostic (no OS-specific APIs).
- Build natively on each target OS for the most reliable result (Linux/macOS/Windows).
- Cross-compiling GUI apps is possible but needs target toolchains/SDKs; native builds are recommended.
- Pdfium is loaded dynamically, so ship the matching `pdfium` library alongside the binary for distribution:
  - Linux: `libpdfium.so`
  - macOS: `libpdfium.dylib`
  - Windows: `pdfium.dll`

## Project layout

```
.
├── Cargo.toml / Cargo.lock
├── Makefile                    # convenience targets (deps, pdfium download, build, run)
├── build.rs                    # generates the embedded third-party license catalog
├── LICENSE
├── README.md
├── VERSION / args.gn           # Pdfium package version and GN build args
├── PDFiumConfig.cmake
├── include/                    # Pdfium public headers
├── lib/                        # libpdfium.so (extracted Pdfium package)
├── licenses/                   # Pdfium + third-party license texts
└── src
    ├── edit.rs                 # edit mode: selection, undo/redo, saving, dialogs
    ├── pdf_ops.rs              # PDF page operations
    └── main.rs
```

The app shows all bundled license texts in its "Third-Party Library Licenses" window (generated at compile time from `Cargo.lock` and `licenses/`).

## Known limitations / next steps

- Single-page view (no continuous scroll yet)
- Re-reads file bytes on render (fine for typical PDFs; can be optimized)
- Editing works on whole pages: page text and form fields cannot be edited
- Form fields, bookmarks, and links may not carry over to inserted, duplicated, or extracted pages
- Editing a digitally signed PDF invalidates its signatures
- No text search / annotations / bookmarks
- For a fully self-contained binary, switch to pdfium static linking (requires building/linking Pdfium per platform) or bundle the dynamic lib in your release package

## Credits

This application was written by [OpenCode](https://opencode.ai/), an AI coding agent, following prompts given through the command line interface. From version 1.1.0 it is also written by Claude, using [Claude Code](https://claude.com/claude-code).
