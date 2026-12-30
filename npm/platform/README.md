# @akbuzat/platform

Official npm distribution of **Akbuzat** — a local web application manager with prebuilt native binaries, bundled operator web UI, and Chromium extension assets.

## Installation

```bash
npm install -g @akbuzat/platform
```

Or run without a global install:

```bash
npx @akbuzat/platform --help
```

### Supported platforms

Prebuilt binaries are installed automatically via `optionalDependencies`:

| OS | Architecture | Package |
| --- | --- | --- |
| Linux (glibc) | x64 | `@akbuzat/platform-linux-x64` |
| Linux (glibc) | arm64 | `@akbuzat/platform-linux-arm64` |
| macOS | arm64 | `@akbuzat/platform-darwin-arm64` |
| macOS | x64 | `@akbuzat/platform-darwin-x64` |
| Windows | x64 | `@akbuzat/platform-win32-x64` |

## Prerequisites

- **Caddy 2** must be available in `PATH` (or pointed to via `CADDY_BIN`).
  - macOS: `brew install caddy`
  - Linux: install `caddy` via your distribution's package manager or [caddyserver.com/download](https://caddyserver.com/download)
  - Windows: `winget install CaddyServer.Caddy` or `scoop install caddy`
- A system secret store (Secret Service on Linux, Keychain on macOS, Credential Manager on Windows).

## Quick start

```bash
akbuzat --version
akbuzat serve ~/.local/share/akbuzat
```

In another terminal:

```bash
export AKBUZAT_RUNTIME=~/.local/share/akbuzat
akbuzat apps list
```

## Environment overrides

- `AKBUZAT_BIN` — path to a custom `akbuzat` binary (overrides the bundled platform package).
- `CADDY_BIN` — path to a custom `caddy` binary (overrides `PATH` lookup).
- `AKBUZAT_UI_DIR` — path to custom web UI static assets (defaults to the bundled operator console).
- `AKBUZAT_EXTENSION_DIR` — path to custom Chromium extension directory (defaults to the bundled extension).

## Documentation

See the [Akbuzat repository](https://github.com/Sdju/akbuzat) for full configuration, API, and SDK documentation.
