import { existsSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import vue from "@vitejs/plugin-vue";
import Icons from "unplugin-icons/vite";
import { defineConfig, type Plugin } from "vite-plus";
import { createConfig as createFeodConfig } from "@o-feod/oxlint-structure-plugin/configs";
import feod from "./feod.config.mjs";
import { checkFeod, checkFeodAsync } from "./scripts/check-feod.mjs";

function architecturePlugin(): Plugin {
  const describe = (errors: ReturnType<typeof checkFeod>) =>
    "FEOD architecture violations:\n" +
    errors
      .map((item: { file: string; message: string }) => `${item.file}: ${item.message}`)
      .join("\n");
  let serving = false;
  return {
    name: "akbuzat-feod",
    configResolved(config) {
      serving = config.command === "serve";
    },
    buildStart() {
      if (serving) return;
      const errors = checkFeod();
      if (errors.length) throw new Error(describe(errors));
    },
    configureServer(server) {
      if (process.env.VITEST || server.config.mode === "test") return;
      checkFeodAsync().then(
        (errors) => {
          if (errors.length) server.config.logger.error(describe(errors));
        },
        (error) => server.config.logger.warn(`FEOD check failed: ${error.message}`),
      );
    },
  };
}

/** Resolves the running Rust Akbuzat daemon origin for Vite dev proxy (never reads/exposes token). */
function resolveDaemonOrigin(): string | undefined {
  if (process.env.AKBUZAT_API) {
    try {
      return new URL(process.env.AKBUZAT_API).origin;
    } catch {
      return undefined;
    }
  }
  const runtime = process.env.AKBUZAT_RUNTIME?.trim();
  if (!runtime) return undefined;
  const file = join(runtime, "client.json");
  if (!existsSync(file)) return undefined;
  try {
    const parsed = JSON.parse(readFileSync(file, "utf8")) as { url?: string };
    return parsed.url ? new URL(parsed.url).origin : undefined;
  } catch {
    return undefined;
  }
}

const daemonOrigin = resolveDaemonOrigin();
const feodLint = createFeodConfig(feod, { rootDir: fileURLToPath(new URL(".", import.meta.url)) });

export default defineConfig({
  build: {
    assetsDir: "_akbuzat/assets",
    rolldownOptions: {
      input: {
        main: fileURLToPath(new URL("./index.html", import.meta.url)),
        remote: fileURLToPath(new URL("./remote.html", import.meta.url)),
        proxy: fileURLToPath(new URL("./proxy.html", import.meta.url)),
        sw: fileURLToPath(new URL("./packages/client/app/sw-entry.ts", import.meta.url)),
      },
      output: {
        entryFileNames(chunkInfo) {
          return chunkInfo.name === "sw" ? "sw.js" : "_akbuzat/assets/[name]-[hash].js";
        },
      },
    },
  },
  plugins: [architecturePlugin(), vue(), Icons({ compiler: "vue3" })],
  resolve: {
    alias: {
      "@app": fileURLToPath(new URL("./packages/client/app", import.meta.url)),
      "@pages": fileURLToPath(new URL("./packages/client/pages", import.meta.url)),
      "@modules": fileURLToPath(new URL("./packages/client/modules", import.meta.url)),
      "@common": fileURLToPath(new URL("./packages/client/common", import.meta.url)),
    },
  },
  server: {
    host: "127.0.0.1",
    port: Number(process.env.AKBUZAT_CLIENT_PORT) || 4188,
    strictPort: true,
    proxy: daemonOrigin
      ? {
          "/api/v1": {
            target: daemonOrigin,
            ws: true,
          },
        }
      : undefined,
  },
  test: {
    include: ["tests/**/*.{test,cases}.{mjs,ts}", "packages/*/tests/**/*.{test,cases}.{mjs,ts}"],
    restoreMocks: true,
    testTimeout: 30_000,
    hookTimeout: 20_000,
  },
  fmt: {},
  staged: {
    "*": "vp fmt --no-error-on-unmatched-pattern",
  },
  lint: {
    jsPlugins: [
      { name: "vite-plus", specifier: "vite-plus/oxlint-plugin" },
      { name: "akbuzat", specifier: "./scripts/lint/akbuzat-plugin.mjs" },
      ...(feodLint.jsPlugins ?? []),
    ],
    rules: {
      "vite-plus/prefer-vite-plus-imports": "error",
      "akbuzat/no-direct-icon-import": "error",
      "akbuzat/no-vue-style-src": "error",
      ...(feodLint.rules as Record<string, "error" | "warn" | "off" | [string, object]>),
    },
    options: { typeAware: true, typeCheck: true },
  },
});
