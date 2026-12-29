import { chromium, expect as baseExpect } from "@playwright/test";
import { existsSync } from "node:fs";
import { mkdir, readFile, stat } from "node:fs/promises";
import { createServer } from "node:http";
import path from "node:path";
import { fileURLToPath } from "node:url";

const scriptsDir = path.dirname(fileURLToPath(import.meta.url));
const desktopRoot = path.resolve(scriptsDir, "..");

function parseArgs(argv) {
  let distDir = path.join(desktopRoot, "dist-web");
  let screenshotsDir = null;
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === "--screenshots") {
      screenshotsDir = argv[++i];
      if (!screenshotsDir) throw new Error("--screenshots requires a directory path");
      screenshotsDir = path.resolve(screenshotsDir);
    } else if (arg === "--dist") {
      const value = argv[++i];
      if (!value) throw new Error("--dist requires a directory path");
      distDir = path.resolve(value);
    } else {
      throw new Error(`Unknown argument: ${arg}`);
    }
  }
  return { distDir, screenshotsDir };
}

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
  ".webmanifest": "application/manifest+json; charset=utf-8",
  ".webp": "image/webp",
  ".woff": "font/woff",
  ".woff2": "font/woff2",
};

function parseHeadersFile(contents) {
  const rules = [];
  let current = null;
  for (const rawLine of contents.split(/\r?\n/)) {
    const trimmed = rawLine.trim();
    if (!trimmed || trimmed.startsWith("#")) continue;
    if (/^\s/.test(rawLine)) {
      if (!current) continue;
      const colon = rawLine.indexOf(":");
      if (colon === -1) continue;
      const key = rawLine.slice(0, colon).trim();
      const value = rawLine.slice(colon + 1).trim();
      if (key) current.headers.push([key, value]);
    } else {
      current = { pattern: trimmed, headers: [] };
      rules.push(current);
    }
  }
  return rules;
}

function matchHeaderPattern(pattern, pathname) {
  if (pattern === pathname) return true;
  if (pattern.endsWith("/*")) {
    const prefix = pattern.slice(0, -1);
    return pathname.startsWith(prefix);
  }
  return false;
}

function applyMatchingHeaders(res, rules, pathname) {
  for (const rule of rules) {
    if (!matchHeaderPattern(rule.pattern, pathname)) continue;
    for (const [key, value] of rule.headers) {
      res.setHeader(key, value);
    }
  }
}

function contentTypeFor(filePath) {
  const ext = path.extname(filePath).toLowerCase();
  return MIME_TYPES[ext] ?? "application/octet-stream";
}

async function startStaticServer(distDir) {
  const headersPath = path.join(distDir, "_headers");
  const rules = existsSync(headersPath)
    ? parseHeadersFile(await readFile(headersPath, "utf8"))
    : [];

  const rootResolved = path.resolve(distDir);
  const server = createServer(async (req, res) => {
    try {
      const requestUrl = new URL(req.url ?? "/", "http://127.0.0.1");
      let rawPath;
      try {
        rawPath = decodeURIComponent(requestUrl.pathname);
      } catch {
        res.statusCode = 400;
        res.end("Bad Request");
        return;
      }
      if (rawPath === "/favicon.ico" && !existsSync(path.join(rootResolved, "favicon.ico"))) {
        res.statusCode = 204;
        res.end();
        return;
      }
      const relative = rawPath === "/" ? "index.html" : rawPath.replace(/^\/+/, "");
      let filePath = path.resolve(rootResolved, relative);
      if (filePath !== rootResolved && !filePath.startsWith(rootResolved + path.sep)) {
        res.statusCode = 403;
        res.end("Forbidden");
        return;
      }
      let isFile = false;
      if (existsSync(filePath)) {
        isFile = (await stat(filePath)).isFile();
      }
      if (!isFile) {
        if (!path.extname(relative)) {
          filePath = path.join(rootResolved, "index.html");
        } else {
          res.statusCode = 404;
          res.end("Not Found");
          return;
        }
      }
      const data = await readFile(filePath);
      const effectivePath = rawPath === "/" ? "/" : rawPath;
      applyMatchingHeaders(res, rules, effectivePath);
      res.setHeader("Content-Type", contentTypeFor(filePath));
      res.setHeader("Content-Length", String(data.byteLength));
      res.statusCode = 200;
      res.end(data);
    } catch (error) {
      res.statusCode = 500;
      res.end(error instanceof Error ? error.message : String(error));
    }
  });

  await new Promise((resolve, reject) => {
    server.once("error", reject);
    server.listen(0, "127.0.0.1", () => resolve());
  });
  const address = server.address();
  if (!address || typeof address === "string") {
    throw new Error("Failed to bind static smoke server on ephemeral port.");
  }
  return { server, url: `http://127.0.0.1:${address.port}` };
}

async function closeEditors(page) {
  await page.evaluate(() => {
    for (const panel of document.querySelectorAll(".popover-panel:popover-open")) {
      /** @type {HTMLElement} */ (panel).hidePopover();
    }
  });
}

async function openEditor(page, name) {
  const panel = page.getByRole("dialog", { name, exact: true });
  const open = await page.evaluate(
    (label) => [...document.querySelectorAll(".popover-panel:popover-open")]
      .some((node) => node.getAttribute("aria-label") === label),
    name,
  );
  if (!open) {
    await closeEditors(page);
    await page.getByRole("button", { name: new RegExp(`^${name}: `) }).click();
    await panel.waitFor();
  }
  const back = panel.locator(".picker-view").getByRole("button", { name: "Back", exact: true });
  if (await back.isVisible()) await back.click();
  return panel;
}

async function pickSearchableOption(panel, label, value) {
  const input = panel.getByRole("combobox", { name: label, exact: true });
  await input.click();
  await input.fill(value);
  await input.press("Enter");
}

async function pickFilterOption(page, panel, label, option) {
  const picker = page.getByRole("group", { name: label, exact: true });
  if (!(await picker.isVisible())) {
    await panel.locator(".multi-select-trigger").and(page.getByRole("button", { name: new RegExp(`^${label}\\b`) })).click();
  }
  await picker.getByRole("button", { name: `Include ${option}`, exact: true }).click();
  const back = panel.locator(".picker-view").getByRole("button", { name: "Back", exact: true });
  if (await back.isVisible()) await back.click();
}

async function clearFilterPicker(page, panel, label) {
  const trigger = panel.locator(".multi-select-trigger").and(page.getByRole("button", { name: new RegExp(`^${label}\\b`) }));
  if (!(await trigger.isVisible())) return;
  const text = (await trigger.innerText()).trim();
  if (!/\bAny\b/i.test(text) && !/\bAll\b/i.test(text)) {
    await trigger.click();
    const picker = page.getByRole("group", { name: label, exact: true });
    const active = picker.locator('button[aria-pressed="true"]');
    while ((await active.count()) > 0) {
      await active.first().click();
    }
    const back = panel.locator(".picker-view").getByRole("button", { name: "Back", exact: true });
    if (await back.isVisible()) await back.click();
  }
}

async function selectExactUpgrade(page, standard, somber) {
  const upgrades = await openEditor(page, "Upgrades");
  await upgrades.getByRole("button", { name: "Use exact levels", exact: true }).click();
  const standardInput = upgrades.getByRole("spinbutton", { name: /Upgrade|Standard/i }).first();
  if (await standardInput.isVisible()) {
    await standardInput.fill(String(standard));
    await standardInput.press("Enter");
  }
  const somberInput = upgrades.getByRole("spinbutton", { name: /Somber/i }).first();
  if (await somberInput.isVisible()) {
    await somberInput.fill(String(somber));
    await somberInput.press("Enter");
  }
  await closeEditors(page);
}

async function selectConvergenceLoadout(page, weapon, affinity, aow, upgrade) {
  const loadout = await openEditor(page, "Loadout");
  await clearFilterPicker(page, loadout, "Affinity");
  await pickSearchableOption(loadout, "Weapon", weapon);
  await pickFilterOption(page, loadout, "Affinity", affinity);
  const aowInput = loadout.getByRole("combobox", { name: /^Ash of War/ }).first();
  if (await aowInput.isEnabled()) {
    await aowInput.click();
    await aowInput.fill(aow);
    await aowInput.press("Enter");
  }
  await closeEditors(page);
  await selectExactUpgrade(page, upgrade, upgrade);
}

async function assertNoHorizontalOverflow(page, label) {
  const metrics = await page.evaluate(() => ({
    scrollWidth: document.documentElement.scrollWidth,
    innerWidth: window.innerWidth,
  }));
  if (metrics.scrollWidth > metrics.innerWidth + 1) {
    throw new Error(
      `Horizontal overflow at ${label}: scrollWidth=${metrics.scrollWidth} > innerWidth=${metrics.innerWidth}`,
    );
  }
}

async function assertPopoverWithinViewport(page, popoverName) {
  const rect = await page.evaluate((label) => {
    const open = [...document.querySelectorAll(".popover-panel:popover-open")]
      .find((node) => node.getAttribute("aria-label") === label);
    if (!open) return null;
    const box = open.getBoundingClientRect();
    return {
      left: box.left,
      right: box.right,
      top: box.top,
      bottom: box.bottom,
      innerWidth: window.innerWidth,
      innerHeight: window.innerHeight,
    };
  }, popoverName);
  if (!rect) {
    throw new Error(`Expected popover "${popoverName}" to be open.`);
  }
  if (rect.left < -1 || rect.right > rect.innerWidth + 1) {
    throw new Error(
      `Popover "${popoverName}" exceeded viewport width: left=${rect.left.toFixed(1)}, right=${rect.right.toFixed(1)}, innerWidth=${rect.innerWidth}`,
    );
  }
  if (rect.top < -1 || rect.bottom > rect.innerHeight + 1) {
    throw new Error(
      `Popover "${popoverName}" exceeded viewport height: top=${rect.top.toFixed(1)}, bottom=${rect.bottom.toFixed(1)}, innerHeight=${rect.innerHeight}`,
    );
  }
}

async function saveScreenshot(page, screenshotsDir, name) {
  if (!screenshotsDir) return;
  await mkdir(screenshotsDir, { recursive: true });
  await page.screenshot({ path: path.join(screenshotsDir, `${name}.png`), fullPage: false });
}

const expect = baseExpect.configure({ timeout: 30_000 });
const { distDir, screenshotsDir } = parseArgs(process.argv.slice(2));

if (!existsSync(path.join(distDir, "index.html"))) {
  throw new Error(`dist-web bundle not found at ${distDir}. Run "npm run build:web" first.`);
}

const { server, url } = await startStaticServer(distDir);
let browser;
let stage = "launch";

const consoleErrors = [];
const pageErrors = [];
const failedRequests = [];
const cspViolations = [];

try {
  browser = await chromium.launch({ headless: true });
  const context = await browser.newContext({
    viewport: { width: 1440, height: 900 },
    acceptDownloads: true,
  });
  const page = await context.newPage();
  page.setDefaultTimeout(30_000);

  await page.addInitScript(() => {
    const win = /** @type {any} */ (window);
    win.__taCspViolations = [];
    document.addEventListener("securitypolicyviolation", (event) => {
      win.__taCspViolations.push({
        directive: event.effectiveDirective,
        blockedURI: event.blockedURI,
        disposition: event.disposition,
      });
    });
  });

  page.on("console", (msg) => {
    if (msg.type() === "error") consoleErrors.push(msg.text());
  });
  page.on("pageerror", (error) => {
    pageErrors.push(error.stack || error.message);
  });
  page.on("requestfailed", (request) => {
    failedRequests.push(`${request.method()} ${request.url()} (${request.failure()?.errorText ?? "failed"})`);
  });
  page.on("response", (response) => {
    if (response.status() >= 400) {
      failedRequests.push(`${response.status()} ${response.url()}`);
    }
  });

  stage = "load app & assert crossOriginIsolated";
  await page.goto(url, { waitUntil: "domcontentloaded" });
  const isolated = await page.evaluate(() => window.crossOriginIsolated);
  if (isolated !== true) {
    throw new Error(`Expected window.crossOriginIsolated === true, got ${String(isolated)}`);
  }

  stage = "vanilla profile load";
  await page.getByText("Snapshot loaded", { exact: true }).waitFor();
  const profileSwitch = page.getByRole("radiogroup", { name: "Game profile" });
  const vanillaRadio = profileSwitch.getByRole("radio", { name: /Vanilla/ });
  await expect(vanillaRadio).toHaveAttribute("aria-checked", "true");
  await expect(vanillaRadio).toContainText("1.17.2");

  const tauriPresent = await page.evaluate(() => "__TAURI_INTERNALS__" in window);
  if (tauriPresent) throw new Error("Expected browser WASM backend, but __TAURI_INTERNALS__ was present.");

  stage = "vanilla search & build detail";
  await page.getByRole("button", { name: "Search", exact: true }).click();
  const firstVanillaRow = page.locator(".result-row").first();
  await firstVanillaRow.waitFor({ timeout: 60_000 });
  const vanillaWeapon = (await firstVanillaRow.locator(".weapon-cell strong").innerText()).trim();
  await firstVanillaRow.click();
  await expect(page.locator(".selected-build-title > strong")).toHaveText(vanillaWeapon);
  await saveScreenshot(page, screenshotsDir, "web-vanilla-desktop");

  stage = "vanilla csv export";
  await page.getByRole("button", { name: "Export CSV", exact: true }).click();
  const downloadPromise = page.waitForEvent("download");
  await page.getByRole("button", { name: "25 rows", exact: true }).click();
  const download = await downloadPromise;
  if (!download.suggestedFilename().endsWith(".csv")) {
    throw new Error(`Expected CSV download, got ${download.suggestedFilename()}`);
  }
  const downloadPath = await download.path();
  if (!downloadPath) throw new Error("CSV download produced no file path.");
  const csvContent = await readFile(downloadPath, "utf8");
  if (!csvContent.trim()) throw new Error("Downloaded CSV was empty.");

  stage = "vanilla paths preview";
  await page.getByRole("navigation").getByRole("button", { name: "Paths", exact: true }).click();
  const pathsPanel = page.locator(".paths-panel");
  await pathsPanel.waitFor({ state: "visible" });
  const pathLevels = pathsPanel.getByRole("spinbutton", { name: "Levels ahead" });
  await pathLevels.fill("5");
  await pathLevels.press("Enter");
  await page.getByRole("button", { name: "Plan levels", exact: true }).click();
  await page.getByRole("list", { name: "Level-up steps", exact: true }).getByRole("listitem").first().waitFor({ timeout: 60_000 });

  stage = "vanilla affinity watch";
  await page.getByRole("navigation").getByRole("button", { name: "Affinity Watch", exact: true }).click();
  const affinityPanel = page.locator(".affinity-panel");
  await affinityPanel.waitFor({ state: "visible" });
  const affinityLevels = affinityPanel.getByRole("spinbutton", { name: "Levels ahead" });
  await affinityLevels.fill("10");
  await affinityLevels.press("Enter");
  await page.getByRole("button", { name: "Watch affinities", exact: true }).click();
  await page.getByRole("table", { name: "Affinity watch rankings" }).locator('[role="row"]').nth(1).waitFor({ timeout: 60_000 });

  stage = "convergence profile load";
  await page.getByRole("navigation").getByRole("button", { name: "Rankings", exact: true }).click();
  const convergenceRadio = profileSwitch.getByRole("radio", { name: /Convergence/ });
  await convergenceRadio.click();
  await page.getByText("Experimental model", { exact: true }).waitFor();
  await expect(convergenceRadio).toContainText("3.0.3");

  // Raise Convergence Custom stats so Godskin Peeler and Uchigatana meet requirements.
  for (const [stat, value] of [["STR", "30"], ["DEX", "40"], ["FAI", "30"]]) {
    const input = page.getByRole("spinbutton", { name: stat, exact: true });
    await input.fill(value);
    await input.press("Enter");
  }

  stage = "convergence Godskin Peeler / Standard / Whirling Black Flames / +10";
  await selectConvergenceLoadout(page, "Godskin Peeler", "Standard", "Whirling Black Flames", 10);
  await page.locator(".search-button").click();
  const peelerRow = page.locator(".result-row").first();
  await peelerRow.waitFor({ timeout: 60_000 });
  await peelerRow.click();
  await expect(page.locator(".selected-build-title > strong")).toHaveText("Godskin Peeler");
  await expect(page.locator(".selection-notes")).toHaveCount(0);

  stage = "convergence Uchigatana / Standard / Poison Moth Flight / +10";
  await selectConvergenceLoadout(page, "Uchigatana", "Standard", "Poison Moth Flight", 10);
  await page.locator(".search-button").click();
  const uchiRow = page.locator(".result-row").first();
  await uchiRow.waitFor({ timeout: 60_000 });
  await uchiRow.click();
  await expect(page.locator(".selected-build-title > strong")).toHaveText("Uchigatana");
  const notes = page.locator(".selection-notes");
  await expect(notes).toBeVisible();
  await expect(notes).toContainText("[Weapon] Poison Moth Flight");
  const routeSummary = page.locator(".inspector .aow-route-details summary").first();
  if (await routeSummary.isVisible()) {
    await routeSummary.click();
    const routeText = await page.locator(".inspector .aow-route-details").first().innerText();
    const childWarningMatches = routeText.match(/\[Weapon\] Poison Moth Flight: conditional child effect/g) ?? [];
    if (childWarningMatches.length !== 1) {
      throw new Error(`Expected deduplicated route child warning once, found ${childWarningMatches.length}`);
    }
  }
  await saveScreenshot(page, screenshotsDir, "web-convergence-desktop");

  stage = "convergence compare (fixed-status profile rule)";
  await page.getByRole("navigation").getByRole("button", { name: "Compare", exact: true }).click();
  await page.getByText("Comparison current", { exact: true }).waitFor({ timeout: 60_000 });
  await expect(page.getByText(/Bleed buildup doesn't change with stats in this profile/i)).toBeVisible();

  stage = "responsive overflow checks";
  await page.getByRole("navigation").getByRole("button", { name: "Rankings", exact: true }).click();
  await page.locator(".rankings-panel:not([data-offstage]) .result-row").first().waitFor({ state: "visible" });
  await page.evaluate(() => Promise.all(document.getAnimations().map((animation) => animation.finished.catch(() => {}))));
  await page.setViewportSize({ width: 1440, height: 900 });
  await assertNoHorizontalOverflow(page, "1440x900");

  await page.setViewportSize({ width: 768, height: 1024 });
  await page.evaluate(() => Promise.all(document.getAnimations().map((animation) => animation.finished.catch(() => {}))));
  await assertNoHorizontalOverflow(page, "768x1024");
  await saveScreenshot(page, screenshotsDir, "web-convergence-tablet");

  await page.setViewportSize({ width: 390, height: 844 });
  await page.evaluate(() => Promise.all(document.getAnimations().map((animation) => animation.finished.catch(() => {}))));
  await assertNoHorizontalOverflow(page, "390x844 (collapsed)");

  // Expand the collapsible mobile query drawer before exercising coverage and More options popovers.
  const mobileQueryToggle = page.locator(".mobile-query-toggle");
  if ((await mobileQueryToggle.isVisible()) && (await mobileQueryToggle.getAttribute("aria-expanded")) === "false") {
    await mobileQueryToggle.click();
    await page.evaluate(() => Promise.all(document.getAnimations().map((animation) => animation.finished.catch(() => {}))));
    await assertNoHorizontalOverflow(page, "390x844 (expanded)");
  }

  // Open coverage popover on Convergence and confirm it stays within the mobile viewport.
  await page.locator(".coverage-token").click();
  await page.getByRole("dialog", { name: "Model coverage and assumptions", exact: true }).waitFor({ state: "visible" });
  await page.evaluate(() => Promise.all(document.getAnimations().map((animation) => animation.finished.catch(() => {}))));
  await assertPopoverWithinViewport(page, "Model coverage and assumptions");
  await closeEditors(page);

  // Open More options popover and confirm it stays within the mobile viewport.
  await openEditor(page, "More options");
  await page.evaluate(() => Promise.all(document.getAnimations().map((animation) => animation.finished.catch(() => {}))));
  await assertPopoverWithinViewport(page, "More options");
  await saveScreenshot(page, screenshotsDir, "web-convergence-mobile");
  await closeEditors(page);

  const collectedViolations = await page.evaluate(() => /** @type {any} */ (window).__taCspViolations ?? []);
  cspViolations.push(...collectedViolations);

  if (consoleErrors.length > 0) {
    throw new Error(`Console errors detected:\n${consoleErrors.join("\n")}`);
  }
  if (pageErrors.length > 0) {
    throw new Error(`Uncaught page errors detected:\n${pageErrors.join("\n")}`);
  }
  if (failedRequests.length > 0) {
    throw new Error(`Failed network requests detected:\n${failedRequests.join("\n")}`);
  }
  if (cspViolations.length > 0) {
    throw new Error(`CSP violations detected:\n${JSON.stringify(cspViolations, null, 2)}`);
  }

  console.log(`WEB_SMOKE_PASSED ${JSON.stringify({ url, vanillaWeapon, csvFilename: download.suggestedFilename() })}`);
} catch (error) {
  const details = [
    `Web smoke stage: ${stage}`,
    consoleErrors.length ? `consoleErrors: ${JSON.stringify(consoleErrors)}` : "",
    pageErrors.length ? `pageErrors: ${JSON.stringify(pageErrors)}` : "",
    failedRequests.length ? `failedRequests: ${JSON.stringify(failedRequests)}` : "",
    cspViolations.length ? `cspViolations: ${JSON.stringify(cspViolations)}` : "",
  ].filter(Boolean).join("\n");
  if (error instanceof Error) {
    error.message = `${error.message}\n${details}`;
    throw error;
  }
  throw new Error(`${String(error)}\n${details}`);
} finally {
  if (browser) await browser.close();
  server.closeAllConnections?.();
  server.close();
}
