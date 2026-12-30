"use strict";

const fs = require("node:fs");
const path = require("node:path");

const PLATFORM_PACKAGES = Object.freeze({
  "linux:x64": Object.freeze({
    pkg: "@akbuzat/platform-linux-x64",
    bin: "bin/akbuzat",
    os: "linux",
    cpu: "x64",
    libc: ["glibc"],
    rustTarget: "x86_64-unknown-linux-gnu",
  }),
  "linux:arm64": Object.freeze({
    pkg: "@akbuzat/platform-linux-arm64",
    bin: "bin/akbuzat",
    os: "linux",
    cpu: "arm64",
    libc: ["glibc"],
    rustTarget: "aarch64-unknown-linux-gnu",
  }),
  "darwin:arm64": Object.freeze({
    pkg: "@akbuzat/platform-darwin-arm64",
    bin: "bin/akbuzat",
    os: "darwin",
    cpu: "arm64",
    rustTarget: "aarch64-apple-darwin",
  }),
  "darwin:x64": Object.freeze({
    pkg: "@akbuzat/platform-darwin-x64",
    bin: "bin/akbuzat",
    os: "darwin",
    cpu: "x64",
    rustTarget: "x86_64-apple-darwin",
  }),
  "win32:x64": Object.freeze({
    pkg: "@akbuzat/platform-win32-x64",
    bin: "bin/akbuzat.exe",
    os: "win32",
    cpu: "x64",
    rustTarget: "x86_64-pc-windows-msvc",
  }),
});

function supportedTargetsList() {
  return Object.keys(PLATFORM_PACKAGES).join(", ");
}

function resolveBinary(options = {}) {
  const platform = options.platform ?? process.platform;
  const arch = options.arch ?? process.arch;
  const env = options.env ?? process.env;
  const requireResolve = options.requireResolve ?? require.resolve;
  const existsSync = options.existsSync ?? fs.existsSync;

  const override = env.AKBUZAT_BIN;
  if (override && override.trim() !== "") {
    return { binPath: override, source: "env" };
  }

  const key = `${platform}:${arch}`;
  const target = PLATFORM_PACKAGES[key];
  if (!target) {
    throw new Error(
      `Unsupported platform for @akbuzat/platform: ${platform}/${arch}.\n` +
        `Supported targets: ${supportedTargetsList()}.\n` +
        `You can build Akbuzat from source with Cargo and set AKBUZAT_BIN=/path/to/akbuzat.`
    );
  }

  let pkgJsonPath;
  try {
    pkgJsonPath = requireResolve(`${target.pkg}/package.json`);
  } catch {
    throw new Error(
      `Could not locate optional platform package "${target.pkg}" for ${platform}/${arch}.\n` +
        `This usually happens if optional dependencies were skipped (e.g. --omit=optional / --no-optional) ` +
        `or if your system uses an unsupported libc (Linux binaries require glibc).\n` +
        `Try reinstalling with: npm install -g @akbuzat/platform\n` +
        `Or point AKBUZAT_BIN to a local akbuzat binary.`
    );
  }

  const binPath = path.join(path.dirname(pkgJsonPath), target.bin);
  if (!existsSync(binPath)) {
    throw new Error(
      `Platform package "${target.pkg}" is installed, but binary is missing at: ${binPath}\n` +
        `Try reinstalling @akbuzat/platform or set AKBUZAT_BIN=/path/to/akbuzat.`
    );
  }

  return { binPath, source: "package", pkg: target.pkg };
}

function buildEnv(options = {}) {
  const packageRoot = options.packageRoot ?? path.resolve(__dirname, "..");
  const env = { ...(options.env ?? process.env) };
  const existsSync = options.existsSync ?? fs.existsSync;

  if (!env.AKBUZAT_UI_DIR) {
    const uiDir = path.join(packageRoot, "dist", "ui");
    if (existsSync(path.join(uiDir, "index.html"))) {
      env.AKBUZAT_UI_DIR = uiDir;
    }
  }

  if (!env.AKBUZAT_EXTENSION_DIR) {
    const extDir = path.join(packageRoot, "dist", "extension");
    if (existsSync(path.join(extDir, "manifest.json"))) {
      env.AKBUZAT_EXTENSION_DIR = extDir;
    }
  }

  return env;
}

module.exports = {
  PLATFORM_PACKAGES,
  resolveBinary,
  buildEnv,
};
