import { sha256 } from "@noble/hashes/sha2";
import { bytesToHex } from "@noble/hashes/utils";
import { isHex64, isValidAkbuzatId } from "./types.ts";
import { validateHubUrl } from "./validation.ts";

export const PROXY_BOOT_PATH = "/_akbuzat/boot";
export const PROXY_BOOT_HASH_PREFIX = "#ak_boot=";
export const SUBDOMAIN_INTERNAL_EXACT = ["/sw.js"] as const;
export const SUBDOMAIN_INTERNAL_PREFIXES = ["/_akbuzat/"] as const;

export interface ProxyBootstrapPayload {
  v: 1;
  app: string;
  hub: string;
  route: string;
  publicHex: string;
  privateKeyHex: string;
  hubOrigin: string;
  expiresAtMs: number;
}

export function isSubdomainInternalPath(pathname: string): boolean {
  if (SUBDOMAIN_INTERNAL_EXACT.some((exact) => pathname === exact)) return true;
  return SUBDOMAIN_INTERNAL_PREFIXES.some((prefix) => pathname.startsWith(prefix));
}

export function isIpHostname(hostname: string): boolean {
  const clean = hostname.replace(/^\[|\]$/g, "");
  if (/^\d{1,3}(\.\d{1,3}){3}$/.test(clean)) return true;
  return clean.includes(":");
}

export function slugifyDnsLabel(raw: string, maxLen: number): string {
  const cleaned = raw
    .toLowerCase()
    .replace(/[^a-z0-9-]+/g, "-")
    .replace(/-+/g, "-")
    .replace(/^-|-$/g, "");
  return cleaned.slice(0, maxLen).replace(/-+$/g, "") || "app";
}

/**
 * Builds an isolated single-level subdomain origin matching `*.<hub-host>`:
 * `https://<app>--<profile>-<digest>.<hub-host>`.
 */
export function buildAppSubdomainOrigin(
  hubOrigin: string,
  appId: string,
  profileId: string,
): string {
  const parsed = new URL(hubOrigin);
  if (isIpHostname(parsed.hostname)) {
    throw new Error(
      "E2E Proxy через поддомены требует доменное имя Hub (например https://hub.example.com или http://localhost:4181), а не IP-адрес",
    );
  }
  // Slugs are for display only. Bind the origin to both full IDs within 63 DNS bytes.
  const digest = bytesToHex(sha256(JSON.stringify([appId, profileId])).subarray(0, 16));
  const label = `${slugifyDnsLabel(appId, 16)}--${slugifyDnsLabel(profileId, 12)}-${digest}`;
  return `${parsed.protocol}//${label}.${parsed.host}`;
}

/** Derives the parent Hub origin by stripping the leading isolated app label. */
export function deriveHubOriginFromSubdomain(subdomainOrigin: string): string {
  try {
    const parsed = new URL(subdomainOrigin);
    const dot = parsed.hostname.indexOf(".");
    if (dot <= 0) return parsed.origin;
    const parentHost = parsed.hostname.slice(dot + 1);
    const portSuffix = parsed.port ? `:${parsed.port}` : "";
    return `${parsed.protocol}//${parentHost}${portSuffix}`;
  } catch {
    return "/";
  }
}

function bytesToBase64Url(bytes: Uint8Array): string {
  let binary = "";
  for (let i = 0; i < bytes.length; i++) {
    binary += String.fromCharCode(bytes[i]!);
  }
  return btoa(binary).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/g, "");
}

function base64UrlToBytes(b64url: string): Uint8Array {
  const padded =
    b64url.replace(/-/g, "+").replace(/_/g, "/") + "===".slice((b64url.length + 3) % 4);
  const binary = atob(padded);
  const out = new Uint8Array(binary.length);
  for (let i = 0; i < binary.length; i++) {
    out[i] = binary.charCodeAt(i);
  }
  return out;
}

export function encodeProxyBootstrapHash(payload: ProxyBootstrapPayload): string {
  const bytes = new TextEncoder().encode(JSON.stringify(payload));
  return `${PROXY_BOOT_HASH_PREFIX}${bytesToBase64Url(bytes)}`;
}

export function decodeProxyBootstrapHash(hash: string): ProxyBootstrapPayload | null {
  if (!hash.startsWith(PROXY_BOOT_HASH_PREFIX)) return null;
  const encoded = hash.slice(PROXY_BOOT_HASH_PREFIX.length).trim();
  if (!encoded) return null;
  try {
    const raw = JSON.parse(
      new TextDecoder().decode(base64UrlToBytes(encoded)),
    ) as Partial<ProxyBootstrapPayload>;
    if (
      raw.v !== 1 ||
      typeof raw.app !== "string" ||
      !isValidAkbuzatId(raw.app) ||
      typeof raw.hub !== "string" ||
      typeof raw.route !== "string" ||
      !isHex64(raw.route) ||
      typeof raw.publicHex !== "string" ||
      !isHex64(raw.publicHex) ||
      typeof raw.privateKeyHex !== "string" ||
      !isHex64(raw.privateKeyHex) ||
      typeof raw.hubOrigin !== "string" ||
      typeof raw.expiresAtMs !== "number"
    ) {
      return null;
    }
    const hub = validateHubUrl(raw.hub);
    const hubOrigin = new URL(raw.hubOrigin).origin;
    return {
      v: 1,
      app: raw.app,
      hub,
      route: raw.route.toLowerCase(),
      publicHex: raw.publicHex.toLowerCase(),
      privateKeyHex: raw.privateKeyHex.toLowerCase(),
      hubOrigin,
      expiresAtMs: raw.expiresAtMs,
    };
  } catch {
    return null;
  }
}

/**
 * Injects the lightweight E2E WebSocket shim into proxied HTML documents.
 */
export function injectWsShimHtml(html: string): string {
  if (html.includes("/_akbuzat/ws-shim.js")) return html;
  const tag = `<script src="/_akbuzat/ws-shim.js"></script>`;
  const headMatch = html.match(/<head(?:\s[^>]*)?>/i);
  if (headMatch && headMatch.index !== undefined) {
    const insertAt = headMatch.index + headMatch[0].length;
    return `${html.slice(0, insertAt)}${tag}${html.slice(insertAt)}`;
  }
  const htmlMatch = html.match(/<html(?:\s[^>]*)?>/i);
  if (htmlMatch && htmlMatch.index !== undefined) {
    const insertAt = htmlMatch.index + htmlMatch[0].length;
    return `${html.slice(0, insertAt)}${tag}${html.slice(insertAt)}`;
  }
  return `${tag}${html}`;
}

// Inspect only the beginning of the document. Map each byte to one code unit
// so the insertion offset is valid even across split, non-ASCII characters.
export function proxyHtmlStream(body: ReadableStream<Uint8Array>, headers: Headers) {
  const encoding = headers.get("content-encoding")?.toLowerCase();
  if (encoding && encoding !== "identity") {
    const decoder = new DecompressionStream(encoding as CompressionFormat);
    body = body.pipeThrough(decoder as ReadableWritablePair<Uint8Array, Uint8Array>);
  }
  headers.delete("content-encoding");
  headers.delete("content-length");
  const prefix = new Uint8Array(16384);
  let size = 0;
  let injected = false;
  function emit(controller: TransformStreamDefaultController<Uint8Array>) {
    const text = String.fromCharCode(...prefix.subarray(0, size));
    const html = injectWsShimHtml(text);
    controller.enqueue(Uint8Array.from(html, (c) => c.charCodeAt(0)));
    injected = true;
  }
  return body.pipeThrough(
    new TransformStream<Uint8Array, Uint8Array>({
      transform(chunk, controller) {
        if (injected) {
          controller.enqueue(chunk);
          return;
        }
        const count = Math.min(chunk.length, prefix.length - size);
        prefix.set(chunk.subarray(0, count), size);
        size += count;
        if (
          size === prefix.length ||
          /<(head|body|script)(?:\s[^>]*)?>/i.test(String.fromCharCode(...prefix.subarray(0, size)))
        ) {
          emit(controller);
          if (count < chunk.length) controller.enqueue(chunk.subarray(count));
        }
      },
      flush(controller) {
        if (!injected && size) emit(controller);
      },
    }),
  );
}
