import { mkdir, writeFile } from "node:fs/promises";
import { fileURLToPath } from "node:url";
import path from "node:path";

const desktopRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const distWebDir = path.join(desktopRoot, "dist-web");
const isPrivate = process.argv.includes("--private");

const robotsTxt = [
  "User-agent: *",
  isPrivate ? "Disallow: /" : "Allow: /",
  "",
].join("\n");

const commonHeaders = [
  "/*",
  ...(isPrivate ? ["  X-Robots-Tag: noindex, nofollow"] : []),
  "  Cross-Origin-Opener-Policy: same-origin",
  "  Cross-Origin-Embedder-Policy: require-corp",
  "  Cross-Origin-Resource-Policy: same-origin",
  "  X-Content-Type-Options: nosniff",
  "  Referrer-Policy: no-referrer",
  "  X-Frame-Options: DENY",
  "  Permissions-Policy: camera=(), microphone=(), geolocation=(), payment=(), usb=()",
  "  Content-Security-Policy: default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; worker-src 'self'; connect-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; font-src 'self' data:; manifest-src 'self'; object-src 'none'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'",
  "",
  "/",
  "  Cache-Control: no-cache",
  "",
  "/index.html",
  "  Cache-Control: no-cache",
  "",
  "/assets/*",
  "  Cache-Control: public, max-age=31536000, immutable",
  "",
].join("\n");

await mkdir(distWebDir, { recursive: true });
await writeFile(path.join(distWebDir, "robots.txt"), robotsTxt, "utf8");
await writeFile(path.join(distWebDir, "_headers"), commonHeaders, "utf8");

console.log(
  `Prepared ${isPrivate ? "private" : "public"} cross-origin-isolated Cloudflare Pages headers and robots.txt in ${distWebDir}`,
);
