import { spawn } from "node:child_process";
import { readdir, readFile } from "node:fs/promises";
import { createServer } from "node:http";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { build } from "vite";

const host = "127.0.0.1";
const basePort = 1420;
const maxPortOffset = 100;
const consoleBodyLimit = 64 * 1024;

const scriptsDir = path.dirname(fileURLToPath(import.meta.url));
const rootDir = path.resolve(scriptsDir, "..");
const srcLibDir = path.join(rootDir, "src", "lib");
const mainEntryPath = path.join(rootDir, "src", "main.tsx");
const browserBackendEntryPath = path.join(srcLibDir, "browser-backend.ts");
const publicDir = path.join(rootDir, "public");

const BRIDGE_ID = "\0ta-e2e-bridge";
const BRIDGE_MODULES = [
  "state",
  "api",
  "analysis-cache",
  "workflows",
  "presets",
  "objectives",
  "session",
];

const MIME_TYPES = {
  ".css": "text/css; charset=utf-8",
  ".html": "text/html; charset=utf-8",
  ".ico": "image/x-icon",
  ".js": "application/javascript; charset=utf-8",
  ".json": "application/json; charset=utf-8",
  ".mjs": "application/javascript; charset=utf-8",
  ".png": "image/png",
  ".svg": "image/svg+xml",
  ".txt": "text/plain; charset=utf-8",
  ".wasm": "application/wasm",
  ".webp": "image/webp",
  ".woff": "font/woff",
  ".woff2": "font/woff2",
};

const CONSOLE_BRIDGE_SCRIPT = `<script>(function(){
if(window.__taE2EConsole)return;window.__taE2EConsole=true;
function send(level,args){
try{
var parts=[];
for(var i=0;i<args.length;i++){
var v=args[i];
if(v&&typeof v==="object"&&v.stack){parts.push(String(v.stack));}
else if(typeof v==="string"){parts.push(v);}
else{try{parts.push(JSON.stringify(v));}catch(_e){parts.push(String(v));}}
}
navigator.sendBeacon("/__e2e-console",new Blob([JSON.stringify({level:level,text:parts.join(" ")})],{type:"application/json"}));
}catch(_e){}
}
["error","warn"].forEach(function(level){
var orig=console[level];
console[level]=function(){send(level,arguments);return orig.apply(this,arguments);};
});
window.addEventListener("error",function(ev){
send("pageerror",[ev.error&&ev.error.stack?ev.error.stack:(ev.message+(ev.filename?" ("+ev.filename+":"+ev.lineno+":"+ev.colno+")":""))]);
});
window.addEventListener("unhandledrejection",function(ev){
var r=ev.reason;
send("unhandledrejection",[r&&r.stack?r.stack:String(r)]);
});
})();</script>`;

function normalizePath(filePath) {
  return path.resolve(filePath).replace(/\\/g, "/").toLowerCase();
}

function contentTypeFor(fileName) {
  const ext = path.extname(fileName).toLowerCase();
  return MIME_TYPES[ext] ?? "application/octet-stream";
}

function cacheControlFor(urlPath) {
  if (urlPath.endsWith(".html") || urlPath === "/") return "no-cache";
  if (urlPath.startsWith("/assets/")) return "public, max-age=31536000, immutable";
  if (urlPath.startsWith("/src/lib/")) return "no-cache";
  return "public, max-age=3600";
}

function injectConsoleBridge(html) {
  const headMatch = /<head[^>]*>/i.exec(html);
  if (headMatch) {
    const insertAt = headMatch.index + headMatch[0].length;
    return `${html.slice(0, insertAt)}\n    ${CONSOLE_BRIDGE_SCRIPT}${html.slice(insertAt)}`;
  }
  return `${CONSOLE_BRIDGE_SCRIPT}\n${html}`;
}

function toBuffer(source) {
  if (typeof source === "string") return Buffer.from(source, "utf8");
  return Buffer.from(source);
}

function outputsFromBuildResult(result) {
  const results = Array.isArray(result) ? result : [result];
  const items = [];
  for (const entry of results) {
    if (entry && Array.isArray(entry.output)) {
      items.push(...entry.output);
    }
  }
  return items;
}

function buildBridgeSource() {
  const lines = BRIDGE_MODULES.map((name, index) => {
    const id = path.join(srcLibDir, `${name}.ts`).replace(/\\/g, "/");
    return `import * as m${index} from ${JSON.stringify(id)};`;
  });
  lines.push("globalThis.__taE2E = {");
  BRIDGE_MODULES.forEach((name, index) => {
    lines.push(`  ${JSON.stringify(name)}: m${index},`);
  });
  lines.push("};");
  return lines.join("\n");
}

function buildShimSource(name, exportNames) {
  const nsExpr = `globalThis.__taE2E[${JSON.stringify(name)}]`;
  const lines = [];
  for (const exp of exportNames) {
    if (exp === "default") {
      lines.push(`const _default = ${nsExpr}.default;`);
      lines.push("export { _default as default };");
    } else {
      lines.push(`export const ${exp} = ${nsExpr}[${JSON.stringify(exp)}];`);
    }
  }
  return `${lines.join("\n")}\n`;
}

async function loadPublicFiles(dir, prefix, assets) {
  let entries;
  try {
    entries = await readdir(dir, { withFileTypes: true });
  } catch (error) {
    if (error && error.code === "ENOENT") return;
    throw error;
  }
  for (const entry of entries) {
    const fullPath = path.join(dir, entry.name);
    const urlPath = `${prefix}/${entry.name}`;
    if (entry.isDirectory()) {
      await loadPublicFiles(fullPath, urlPath, assets);
    } else if (entry.isFile()) {
      const body = await readFile(fullPath);
      assets.set(urlPath, {
        body,
        contentType: contentTypeFor(entry.name),
        cacheControl: cacheControlFor(urlPath),
      });
    }
  }
}

async function buildInMemoryAssets() {
  const assets = new Map();
  const bridgeExports = new Map();
  const normalizedMain = normalizePath(mainEntryPath);
  const normalizedBrowserBackend = normalizePath(browserBackendEntryPath);
  const normalizedBridgeModules = new Map(
    BRIDGE_MODULES.map((name) => [normalizePath(path.join(srcLibDir, `${name}.ts`)), name]),
  );

  const e2ePlugin = {
    name: "ta-e2e-in-memory-bridge",
    enforce: "pre",
    resolveId(source, importer) {
      if (source === BRIDGE_ID) return BRIDGE_ID;
      if (
        source === "./browser-backend"
        || source === "./browser-backend.ts"
        || source === "/src/lib/browser-backend.ts"
      ) {
        if (importer && normalizePath(importer) === normalizedBrowserBackend) {
          return null;
        }
        return { id: "/src/lib/browser-backend.ts", external: true };
      }
      return null;
    },
    load(id) {
      if (id === BRIDGE_ID) return buildBridgeSource();
      return null;
    },
    transform(code, id) {
      const cleanId = id.split("?")[0];
      if (normalizePath(cleanId) === normalizedMain) {
        return { code: `import ${JSON.stringify(BRIDGE_ID)};\n${code}`, map: null };
      }
      return null;
    },
    generateBundle() {
      for (const moduleId of this.getModuleIds()) {
        const cleanId = moduleId.split("?")[0];
        const name = normalizedBridgeModules.get(normalizePath(cleanId));
        if (!name) continue;
        const info = this.getModuleInfo(moduleId);
        if (info && Array.isArray(info.exports)) {
          bridgeExports.set(name, info.exports);
        }
      }
    },
  };

  const mainResult = await build({
    root: rootDir,
    base: "/",
    mode: "development",
    logLevel: "error",
    define: {
      "import.meta.env.DEV": "true",
      "import.meta.env.PROD": "false",
    },
    plugins: [e2ePlugin],
    build: {
      write: false,
      emptyOutDir: false,
      minify: false,
      sourcemap: false,
      copyPublicDir: false,
      rollupOptions: {
        input: {
          main: path.join(rootDir, "index.html"),
          aowSelect: path.join(rootDir, "tests", "aow-select.html"),
        },
      },
    },
  });

  for (const item of outputsFromBuildResult(mainResult)) {
    const urlPath = `/${item.fileName.replace(/\\/g, "/")}`;
    const raw = item.type === "chunk" ? item.code : item.source;
    const isHtml = urlPath.endsWith(".html");
    const body = isHtml ? Buffer.from(injectConsoleBridge(toBuffer(raw).toString("utf8")), "utf8") : toBuffer(raw);
    assets.set(urlPath, {
      body,
      contentType: contentTypeFor(item.fileName),
      cacheControl: cacheControlFor(urlPath),
    });
  }

  for (const name of BRIDGE_MODULES) {
    const exportsList = bridgeExports.get(name);
    if (!exportsList) {
      throw new Error(`E2E bridge failed to capture exports for /src/lib/${name}.ts`);
    }
    const urlPath = `/src/lib/${name}.ts`;
    assets.set(urlPath, {
      body: Buffer.from(buildShimSource(name, exportsList), "utf8"),
      contentType: "application/javascript; charset=utf-8",
      cacheControl: cacheControlFor(urlPath),
    });
  }

  // Keep browser-backend.ts as a standalone lazily loaded ES module at /src/lib/browser-backend.ts
  // so page.route() tests can intercept it and dynamic imports share one singleton instance.
  const shimExternalMap = new Map([
    ["./session", "/src/lib/session.ts"],
    ["./session.ts", "/src/lib/session.ts"],
    ["./objectives", "/src/lib/objectives.ts"],
    ["./objectives.ts", "/src/lib/objectives.ts"],
  ]);

  const backendResult = await build({
    root: rootDir,
    configFile: false,
    base: "/",
    mode: "development",
    logLevel: "error",
    define: {
      "import.meta.env.DEV": "true",
      "import.meta.env.PROD": "false",
    },
    plugins: [
      {
        name: "ta-e2e-browser-backend-shims",
        enforce: "pre",
        resolveId(source) {
          const target = shimExternalMap.get(source);
          if (target) return { id: target, external: true };
          return null;
        },
      },
    ],
    build: {
      write: false,
      emptyOutDir: false,
      minify: false,
      sourcemap: false,
      copyPublicDir: false,
      lib: {
        entry: browserBackendEntryPath,
        formats: ["es"],
        fileName: () => "browser-backend.js",
      },
    },
  });

  const backendChunk = outputsFromBuildResult(backendResult).find((item) => item.type === "chunk");
  if (!backendChunk) {
    throw new Error("E2E server failed to build /src/lib/browser-backend.ts");
  }
  assets.set("/src/lib/browser-backend.ts", {
    body: Buffer.from(backendChunk.code, "utf8"),
    contentType: "application/javascript; charset=utf-8",
    cacheControl: cacheControlFor("/src/lib/browser-backend.ts"),
  });

  await loadPublicFiles(publicDir, "", assets);

  return assets;
}

function handleConsoleBeacon(req, res) {
  let size = 0;
  let overflowed = false;
  const chunks = [];
  req.on("data", (chunk) => {
    size += chunk.length;
    if (size > consoleBodyLimit) {
      overflowed = true;
      chunks.length = 0;
      return;
    }
    chunks.push(chunk);
  });
  req.on("end", () => {
    if (!overflowed && chunks.length > 0) {
      try {
        const payload = JSON.parse(Buffer.concat(chunks).toString("utf8"));
        const level = typeof payload?.level === "string" ? payload.level : "log";
        const text = typeof payload?.text === "string" ? payload.text : "";
        const line = `[browser:${level}] ${text}\n`;
        if (level === "warn") {
          process.stdout.write(line);
        } else {
          process.stderr.write(line);
        }
      } catch {
        // Ignore malformed beacon payloads.
      }
    }
    res.writeHead(204);
    res.end();
  });
  req.on("error", () => {
    if (!res.headersSent) {
      res.writeHead(400);
    }
    res.end();
  });
}

function createStaticServer(assets) {
  const indexAsset = assets.get("/index.html");
  if (!indexAsset) {
    throw new Error("E2E build did not emit /index.html");
  }

  const server = createServer((req, res) => {
    const method = req.method ?? "GET";
    const parsed = new URL(req.url ?? "/", `http://${host}`);
    const pathname = decodeURIComponent(parsed.pathname);

    if (pathname === "/__e2e-console" && method === "POST") {
      handleConsoleBeacon(req, res);
      return;
    }

    if (method !== "GET" && method !== "HEAD") {
      res.writeHead(405, { "Content-Type": "text/plain; charset=utf-8" });
      res.end("Method Not Allowed");
      return;
    }

    const asset = pathname === "/" ? indexAsset : assets.get(pathname);
    if (!asset) {
      res.writeHead(404, { "Content-Type": "text/plain; charset=utf-8" });
      res.end("Not Found");
      return;
    }

    res.writeHead(200, {
      "Content-Type": asset.contentType,
      "Content-Length": asset.body.byteLength,
      "Cache-Control": asset.cacheControl,
      Connection: "keep-alive",
    });
    if (method === "HEAD") {
      res.end();
      return;
    }
    res.end(asset.body);
  });

  server.keepAliveTimeout = 60_000;
  server.headersTimeout = 65_000;
  return server;
}

function listenOnFreePort(server) {
  return new Promise((resolve, reject) => {
    let port = basePort;

    const tryListen = () => {
      const onError = (error) => {
        server.off("listening", onListening);
        if (error && error.code === "EADDRINUSE" && port < basePort + maxPortOffset) {
          port += 1;
          tryListen();
          return;
        }
        reject(error);
      };
      const onListening = () => {
        server.off("error", onError);
        const address = server.address();
        const actualPort = typeof address === "object" && address ? address.port : port;
        resolve(`http://${host}:${actualPort}/`);
      };
      server.once("error", onError);
      server.once("listening", onListening);
      server.listen(port, host);
    };

    tryListen();
  });
}

function closeServer(server) {
  return new Promise((resolve) => {
    server.closeAllConnections?.();
    server.close(() => resolve());
  });
}

function runPlaywright(baseUrl, onChild) {
  return new Promise((resolve, reject) => {
    const child = spawn(
      process.execPath,
      ["./node_modules/@playwright/test/cli.js", "test", ...process.argv.slice(2)],
      {
        env: { ...process.env, PLAYWRIGHT_BASE_URL: baseUrl, PW_TEST_HTML_REPORT_OPEN: "never" },
        shell: false,
        stdio: "inherit",
      },
    );
    onChild(child);

    child.once("error", reject);
    child.once("exit", (code, signal) => {
      onChild(null);
      if (signal) {
        reject(new Error(`Playwright exited with signal ${signal}`));
        return;
      }
      resolve(code ?? 1);
    });
  });
}

let server = null;
let activeChild = null;
let shuttingDown = false;

const shutdown = (signal) => {
  if (shuttingDown) return;
  shuttingDown = true;
  if (activeChild && !activeChild.killed) {
    activeChild.kill(signal);
  }
  if (server) {
    const toClose = server;
    server = null;
    void closeServer(toClose).finally(() => {
      process.exit(128 + (signal === "SIGINT" ? 2 : 15));
    });
    return;
  }
  process.exit(128 + (signal === "SIGINT" ? 2 : 15));
};

process.on("SIGINT", () => shutdown("SIGINT"));
process.on("SIGTERM", () => shutdown("SIGTERM"));

try {
  const assets = await buildInMemoryAssets();
  server = createStaticServer(assets);
  const baseUrl = await listenOnFreePort(server);
  const code = await runPlaywright(baseUrl, (child) => {
    activeChild = child;
  });
  process.exitCode = code;
} finally {
  if (server) {
    await closeServer(server);
    server = null;
  }
}
