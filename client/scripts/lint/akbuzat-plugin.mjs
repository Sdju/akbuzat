import { readFileSync } from "node:fs";
import path from "node:path";
import { parse as parseVueSfc } from "vue/compiler-sfc";

const ICON_PREFIX = "~icons/";
const ICON_REGISTRY = "packages/client/modules/ui/icons/sets.ts";

const pathOf = (context) => {
  const filename =
    typeof context.filename === "string" ? context.filename : context.getFilename?.();
  return typeof filename === "string" ? filename.replace(/\\/g, "/") : "";
};

const isIconImport = (value) => typeof value === "string" && value.startsWith(ICON_PREFIX);

const noDirectIconImport = {
  meta: {
    type: "problem",
    docs: {
      description:
        "Icons come from the shared registry: import them by name through <AppIcon>, never from ~icons directly",
    },
    schema: [],
    messages: {
      direct:
        "'{{source}}' bypasses the icon registry. Add the icon to packages/client/modules/ui/icons/sets.ts and render it with <AppIcon name=\"…\" />.",
    },
  },
  create(context) {
    if (pathOf(context).endsWith(ICON_REGISTRY)) return {};
    const report = (node, source) => {
      context.report({ node, messageId: "direct", data: { source } });
    };
    return {
      ImportDeclaration(node) {
        if (isIconImport(node.source?.value)) report(node.source, node.source.value);
      },
      ExportNamedDeclaration(node) {
        if (isIconImport(node.source?.value)) report(node.source, node.source.value);
      },
      ExportAllDeclaration(node) {
        if (isIconImport(node.source?.value)) report(node.source, node.source.value);
      },
      ImportExpression(node) {
        if (isIconImport(node.source?.value)) report(node.source, node.source.value);
      },
    };
  },
};

const noVueStyleSrc = {
  meta: {
    type: "problem",
    docs: {
      description:
        'Styles stay inside the Vue SFC: <style src="…"> that extracts CSS into a separate file is forbidden',
    },
    schema: [],
    messages: {
      src: "Vue SFC <style> blocks must not use src ({{source}}). Keep the CSS inside the component's <style> block.",
    },
  },
  create(context) {
    const filename = pathOf(context);
    if (!filename.endsWith(".vue")) return {};
    const file = path.resolve(filename);
    let styles = [];
    try {
      const source = readFileSync(file, "utf8");
      styles = parseVueSfc(source, { filename }).descriptor.styles.filter((style) => style.src);
    } catch {
      return {};
    }
    if (!styles.length) return {};
    return {
      Program(node) {
        for (const style of styles) {
          context.report({
            node,
            messageId: "src",
            data: { source: style.src === true ? "src" : String(style.src) },
          });
        }
      },
    };
  },
};

export default {
  meta: { name: "akbuzat", version: "1.0.0" },
  rules: {
    "no-direct-icon-import": noDirectIconImport,
    "no-vue-style-src": noVueStyleSrc,
  },
};
