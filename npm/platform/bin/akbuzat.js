#!/usr/bin/env node
"use strict";

const { spawn } = require("node:child_process");
const path = require("node:path");
const { resolveBinary, buildEnv } = require("../lib/resolve.js");

let resolved;
try {
  resolved = resolveBinary();
} catch (err) {
  process.stderr.write(`akbuzat: ${err.message}\n`);
  process.exit(1);
}

const packageRoot = path.resolve(__dirname, "..");
const env = buildEnv({ packageRoot });

const child = spawn(resolved.binPath, process.argv.slice(2), {
  stdio: "inherit",
  env,
});

const forwardSignal = (signal) => {
  if (!child.killed) {
    try {
      child.kill(signal);
    } catch {
      // Child already exited.
    }
  }
};

process.on("SIGINT", () => forwardSignal("SIGINT"));
process.on("SIGTERM", () => forwardSignal("SIGTERM"));
process.on("SIGHUP", () => forwardSignal("SIGHUP"));

child.on("error", (err) => {
  process.stderr.write(
    `akbuzat: failed to launch binary "${resolved.binPath}": ${err.message}\n`
  );
  process.exit(1);
});

child.on("exit", (code, signal) => {
  if (signal) {
    process.kill(process.pid, signal);
    return;
  }
  process.exit(code ?? 1);
});
