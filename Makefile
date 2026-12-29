# pdf-viewer Makefile
# Cross-platform Rust PDF viewer with basic editing (Linux / macOS / Windows)
#
# Typical Linux setup:
#   make deps-ubuntu
#   make install-rust-unix
#   # then restart shell or: . "$HOME/.cargo/env"
#   make pdfium-linux-x64
#   make build
#   make run PDF=/path/to/file.pdf
#   sudo make install     # optional: system-wide install + desktop entry

SHELL := /bin/bash
PDF ?=
CARGO ?= cargo
PREFIX ?= /usr/local
SUDO ?= sudo
BINDIR := $(PREFIX)/bin
LIBDIR := $(PREFIX)/lib
APPDIR := $(PREFIX)/share/applications
UNAME_S := $(shell uname -s 2>/dev/null || echo Windows)
ifeq ($(OS),Windows_NT)
UNAME_S := Windows
endif
PDFIUM_DIR_LINUX := $(CURDIR)/lib
PDFIUM_DIR_MAC := $(CURDIR)/lib
PDFIUM_DIR_WIN := $(CURDIR)/bin

# Auto-pick Pdfium dir for run target
ifeq ($(UNAME_S),Darwin)
PDFIUM_DIR := $(PDFIUM_DIR_MAC)
else ifeq ($(UNAME_S),Windows)
PDFIUM_DIR := $(PDFIUM_DIR_WIN)
else
PDFIUM_DIR := $(PDFIUM_DIR_LINUX)
endif

.PHONY: help \
	install-rust-unix install-rust-windows \
	deps-ubuntu \
	pdfium-linux-x64 pdfium-macos-arm64 pdfium-macos-x64 pdfium-windows-x64 \
	build release run run-pdf run-linux run-macos run-windows \
	install uninstall \
	check fmt clean clean-pdfium

help:
	@echo "Targets:"
	@echo "  install-rust-unix      Install Rust via rustup (Linux/macOS)"
	@echo "  install-rust-windows   Install Rust via winget (Windows PowerShell)"
	@echo "  deps-ubuntu            Install Linux build deps (Ubuntu/Debian)"
	@echo "  pdfium-linux-x64       Download Pdfium library for Linux x64"
	@echo "  pdfium-macos-arm64     Download Pdfium library for macOS Apple Silicon"
	@echo "  pdfium-macos-x64       Download Pdfium library for macOS Intel"
	@echo "  pdfium-windows-x64     Download Pdfium library for Windows x64 (PowerShell)"
	@echo "  build                  Build release binary"
	@echo "  run                    Run with Pdfium path, no file (file dialog)"
	@echo "  run-pdf                Run with Pdfium path and a file: make run-pdf PDF=/path/to/file.pdf"
	@echo "  run-linux              Run on Linux. Use: make run-linux PDF=/path/to/file.pdf"
	@echo "  run-macos              Run on macOS. Use: make run-macos PDF=/path/to/file.pdf"
	@echo "  run-windows            Run on Windows (PowerShell). Use: make run-windows PDF=C:\\path\\file.pdf"
	@echo "  install                Install to $(PREFIX) (binary, Pdfium, desktop entry) - Linux, uses sudo"
	@echo "  uninstall              Remove installed files from $(PREFIX) - Linux, uses sudo"
	@echo "  check                  Cargo check"
	@echo "  fmt                    Format code"
	@echo "  clean                  Remove build artifacts"
	@echo "  clean-pdfium           Remove downloaded Pdfium files"

# --- Rust toolchain ---

install-rust-unix:
	curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y
	@echo ""
	@echo "Rust installed. Run: source \"$$HOME/.cargo/env\""

install-rust-windows:
	powershell -NoProfile -Command "winget install Rustlang.Rustup"

# --- System dependencies ---

deps-ubuntu:
	sudo apt-get update
	sudo apt-get install -y \
		build-essential \
		pkg-config \
		libclang-dev \
		libxkbcommon-dev \
		libwayland-dev \
		libx11-dev \
		libxcursor-dev \
		libxrandr-dev \
		libxi-dev \
		libgl1-mesa-dev \
		libegl1-mesa-dev \
		libfontconfig1-dev

# --- Pdfium runtime library (dynamic) ---

pdfium-linux-x64:
	curl -L -o pdfium.tgz https://github.com/bblanchon/pdfium-binaries/releases/latest/download/pdfium-linux-x64.tgz
	tar -xzf pdfium.tgz --exclude LICENSE
	rm -f pdfium.tgz
	@echo "Pdfium extracted. Library: $(PDFIUM_DIR_LINUX)/libpdfium.so"

pdfium-macos-arm64:
	curl -L -o pdfium.tgz https://github.com/bblanchon/pdfium-binaries/releases/latest/download/pdfium-mac-arm64.tgz
	tar -xzf pdfium.tgz --exclude LICENSE
	rm -f pdfium.tgz
	@echo "Pdfium extracted. Library: $(PDFIUM_DIR_MAC)/libpdfium.dylib"

pdfium-macos-x64:
	curl -L -o pdfium.tgz https://github.com/bblanchon/pdfium-binaries/releases/latest/download/pdfium-mac-x64.tgz
	tar -xzf pdfium.tgz --exclude LICENSE
	rm -f pdfium.tgz
	@echo "Pdfium extracted. Library: $(PDFIUM_DIR_MAC)/libpdfium.dylib"

pdfium-windows-x64:
	powershell -NoProfile -Command "Invoke-WebRequest -Uri https://github.com/bblanchon/pdfium-binaries/releases/latest/download/pdfium-win-x64.tgz -OutFile pdfium.tgz; tar -xzf pdfium.tgz --exclude LICENSE; Remove-Item pdfium.tgz"
	@echo "Pdfium extracted. Library: $(PDFIUM_DIR_WIN)/pdfium.dll"

# --- Build / run ---

build:
	$(CARGO) build --release

release: build

check:
	$(CARGO) check

fmt:
	$(CARGO) fmt

run:
	PDFIUM_DYNAMIC_LIB_PATH="$(PDFIUM_DIR)" $(CARGO) run --release

run-pdf:
	@if [ -n "$(PDF)" ]; then \
		PDFIUM_DYNAMIC_LIB_PATH="$(PDFIUM_DIR)" $(CARGO) run --release -- "$(PDF)"; \
	else \
		PDFIUM_DYNAMIC_LIB_PATH="$(PDFIUM_DIR)" $(CARGO) run --release; \
	fi

run-linux:
	@if [ -n "$(PDF)" ]; then \
		PDFIUM_DYNAMIC_LIB_PATH="$(PDFIUM_DIR_LINUX)" $(CARGO) run --release -- "$(PDF)"; \
	else \
		PDFIUM_DYNAMIC_LIB_PATH="$(PDFIUM_DIR_LINUX)" $(CARGO) run --release; \
	fi

run-macos:
	@if [ -n "$(PDF)" ]; then \
		PDFIUM_DYNAMIC_LIB_PATH="$(PDFIUM_DIR_MAC)" $(CARGO) run --release -- "$(PDF)"; \
	else \
		PDFIUM_DYNAMIC_LIB_PATH="$(PDFIUM_DIR_MAC)" $(CARGO) run --release; \
	fi

run-windows:
	powershell -NoProfile -Command "$$env:PDFIUM_DYNAMIC_LIB_PATH='$(PDFIUM_DIR_WIN)'; if ('$(PDF)' -ne '') { cargo run --release -- '$(PDF)' } else { cargo run --release }"

# --- System install (Linux) ---

install: build
	$(SUDO) install -d "$(BINDIR)" "$(LIBDIR)" "$(APPDIR)"
	$(SUDO) install -m 755 target/release/pdf-viewer "$(BINDIR)/pdf-viewer"
	$(SUDO) install -m 755 "$(PDFIUM_DIR_LINUX)/libpdfium.so" "$(LIBDIR)/libpdfium.so"
	$(SUDO) ldconfig
	$(SUDO) install -m 644 pdf-viewer.desktop "$(APPDIR)/pdf-viewer.desktop"
	@echo "Installed. Launch 'pdf-viewer' or use the PDF Viewer entry in the application menu."

uninstall:
	$(SUDO) rm -f "$(BINDIR)/pdf-viewer" "$(LIBDIR)/libpdfium.so" "$(APPDIR)/pdf-viewer.desktop"
	$(SUDO) ldconfig

clean:
	$(CARGO) clean

clean-pdfium:
	rm -rf lib bin include pdfium.tgz VERSION args.gn
