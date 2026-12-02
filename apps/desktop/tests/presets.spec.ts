import { expect, test } from "@playwright/test";
import { chooseClass, openEditor, openSection } from "./editors";

// The button names the selected saved build: "Replace <name> with current setup".
const REPLACE = /^Replace .+ with current setup$/;

for (const outcome of ["cancelled", "failed"] as const) {
  test(`keeps the saved comparison when its upgrade series is ${outcome}`, async ({ page }) => {
    await page.goto("/");
    await page.getByRole("button", { name: "Search", exact: true }).click();
    await expect(page.getByText("4 ranked rows", { exact: true })).toBeVisible();
    await page.getByRole("navigation").getByRole("button", { name: "Compare", exact: true }).click();
    await expect(page.getByText("Comparison current", { exact: true })).toBeVisible();
    await openSection(page, "Saved Builds");
    await page.getByRole("button", { name: "Save new", exact: true }).click();
    await page.reload();
    await page.getByText("Snapshot loaded", { exact: true }).waitFor();
    await openSection(page, "Saved Builds");
    await page.getByRole("button", { name: "Load", exact: true }).click();
    const savedTarget = await page.evaluate(async () => {
      const { useDesktopStore } = await import("/src/lib/state.ts");
      const { api } = await import("/src/lib/api.ts");
      const target = useDesktopStore.getState().compareTarget!;
      const probe = { calls: 0, fail: () => {} };
      api.buildUpgradeSeries = (_base, _row, _maxUpgrade, signal) => new Promise((_resolve, reject) => {
        probe.calls += 1;
        probe.fail = () => reject(new Error("saved comparison upgrade failed"));
        signal?.addEventListener("abort", () => reject(new Error("cancelled")), { once: true });
      });
      Object.assign(window, { savedSeriesProbe: probe });
      return { weaponName: target.weaponName, affinity: target.affinity };
    });
    await page.getByRole("navigation").getByRole("button", { name: "Compare", exact: true }).click();
    await page.waitForFunction(() => (window as any).savedSeriesProbe.calls > 0);
    if (outcome === "failed") {
      await page.evaluate(() => (window as any).savedSeriesProbe.fail());
      await expect(page.locator('.error-strip[role="alert"]')).toContainText("saved comparison upgrade failed");
    }
    await page.getByRole("navigation").getByRole("button", { name: "Paths", exact: true }).click();
    await expect(page.locator(".path-lane").nth(1)).toContainText(`${savedTarget.weaponName} / ${savedTarget.affinity}`);
    expect(await page.evaluate(async () => {
      const { useDesktopStore } = await import("/src/lib/state.ts");
      const target = useDesktopStore.getState().compareTarget;
      return target && { weaponName: target.weaponName, affinity: target.affinity };
    })).toEqual(savedTarget);
  });
}

for (const withPins of [false, true]) {
  test(`restores the saved active comparison through Compare and Paths ${withPins ? "without replacing pins" : "without pins"}`, async ({ page }) => {
    await page.goto("/");
    await page.getByRole("button", { name: "Search", exact: true }).click();
    await expect(page.getByText("4 ranked rows", { exact: true })).toBeVisible();
    await page.getByRole("navigation").getByRole("button", { name: "Compare", exact: true }).click();
    await expect(page.getByText("Comparison current", { exact: true })).toBeVisible();
    await page.getByRole("navigation").getByRole("button", { name: "Rankings", exact: true }).click();
    const savedTarget = await page.evaluate(async withPins => {
      const { useDesktopStore } = await import("/src/lib/state.ts");
      const state = useDesktopStore.getState();
      const target = state.rows[2];
      useDesktopStore.setState({ compareTarget: target, compareBench: withPins ? [state.rows[1]] : [] });
      return { weaponName: target.weaponName, affinity: target.affinity };
    }, withPins);
    await openSection(page, "Saved Builds");
    await page.getByRole("button", { name: "Save new", exact: true }).click();
    await page.reload();
    await page.getByText("Snapshot loaded", { exact: true }).waitFor();
    await page.evaluate(async () => {
      const { useDesktopStore } = await import("/src/lib/state.ts");
      useDesktopStore.getState().patchCompareControls({ weaponName: "Claymore", matchSelectedAow: false });
    });
    await openSection(page, "Saved Builds");
    await page.getByRole("button", { name: "Load", exact: true }).click();
    await page.locator(".result-row").click();
    await page.getByRole("navigation").getByRole("button", { name: "Compare", exact: true }).click();
    await expect(page.getByText("Comparison current", { exact: true })).toBeVisible();
    await expect.poll(() => page.evaluate(async () => {
      const { useDesktopStore } = await import("/src/lib/state.ts");
      const target = useDesktopStore.getState().compareTarget;
      return target && { weaponName: target.weaponName, affinity: target.affinity };
    })).toEqual(savedTarget);
    await openEditor(page, "Comparison filters");
    await expect(page.getByRole("combobox", { name: "Compare Weapon", exact: true })).not.toHaveValue("Claymore");
    const pins = await page.evaluate(async () => {
      const { useDesktopStore } = await import("/src/lib/state.ts");
      return useDesktopStore.getState().compareBench;
    });
    expect(pins).toHaveLength(withPins ? 1 : 0);
    await page.getByRole("navigation").getByRole("button", { name: "Paths", exact: true }).click();
    await expect(page.locator(".path-lane").nth(1)).toContainText(`${savedTarget.weaponName} / ${savedTarget.affinity}`);
    await page.getByRole("navigation").getByRole("button", { name: "Compare", exact: true }).click();
    await expect(page.getByText("Comparison current", { exact: true })).toBeVisible();
    await page.getByRole("navigation").getByRole("button", { name: "Paths", exact: true }).click();
    await expect(page.locator(".path-lane").nth(1)).toContainText(`${savedTarget.weaponName} / ${savedTarget.affinity}`);
    await page.getByRole("navigation").getByRole("button", { name: "Compare", exact: true }).click();
    await expect(page.getByText("Comparison current", { exact: true })).toBeVisible();
    await openEditor(page, "Comparison filters");
    await page.getByRole("checkbox", { name: "Smithing", exact: true }).uncheck();
    await page.getByRole("checkbox", { name: "Somber", exact: true }).uncheck();
    await expect(page.getByText("Comparison current", { exact: true })).toBeVisible();
    await page.getByRole("checkbox", { name: "Smithing", exact: true }).check();
    await page.getByRole("checkbox", { name: "Somber", exact: true }).check();
    await expect(page.getByText("Comparison current", { exact: true })).toBeVisible();
    await expect(page.getByRole("group", { name: "Saved target", exact: true })).toHaveCount(0);
  });
}

test("rejects malformed comparison pins without importing them or disabling search", async ({ page }) => {
  const crashes: string[] = [];
  page.on("pageerror", error => crashes.push(error.message));
  await page.goto("/");
  await openSection(page, "Saved Builds");
  await page.getByRole("button", { name: "Save new", exact: true }).click();
  const malformed = await page.evaluate(() => {
    const key = Object.keys(localStorage).find(key => key.startsWith("tarnisheds-arsenal.savedBuild.v2."))!;
    const preset = JSON.parse(localStorage.getItem(key)!);
    preset.compareBench = [null];
    return JSON.stringify(preset);
  });
  const before = await page.evaluate(() => JSON.stringify(localStorage));
  await page.locator(".saved-build-import summary").click();
  await page.getByRole("textbox", { name: "Import JSON or share text", exact: true }).fill(malformed);
  await expect(page.getByRole("button", { name: "Import", exact: true })).toBeDisabled();
  await expect(page.getByText(/compareBench\[0\] must be a build/)).toBeVisible();
  expect(await page.evaluate(() => JSON.stringify(localStorage))).toBe(before);
  await page.getByRole("button", { name: "Load", exact: true }).click();
  await page.getByRole("button", { name: "Search", exact: true }).click();
  await expect(page.getByText("4 ranked rows")).toBeVisible();
  expect(crashes).toEqual([]);
});

for (const stale of [false, true]) {
  test(`loads ${stale ? "a recomputed stale result" : "a saved result"} when optional comparison storage fails`, async ({ page }) => {
    await page.goto("/");
    await page.getByRole("button", { name: "Search", exact: true }).click();
    await expect(page.getByText("4 ranked rows")).toBeVisible();
    await page.locator(".result-row").first().getByRole("button", { name: /^Compare / }).click();
    await openSection(page, "Saved Builds");
    await page.getByRole("button", { name: "Save new", exact: true }).click();
    const stored = await page.evaluate((stale) => {
      const key = Object.keys(localStorage).find(key => key.startsWith("tarnisheds-arsenal.savedBuild.v2."))!;
      if (stale) {
        const preset = JSON.parse(localStorage.getItem(key)!);
        preset.dataVersion = "vanilla:4:old:old";
        localStorage.setItem(key, JSON.stringify(preset));
      }
      return { key, value: localStorage.getItem(key) };
    }, stale);
    // The library reads a record when it is selected, so pick the edited record again.
    const saved = page.getByRole("combobox", { name: "Saved", exact: true });
    const id = await saved.inputValue();
    await saved.selectOption("");
    await saved.selectOption(id);
    await page.getByRole("checkbox", { name: "Two-handing", exact: true }).check();
    await page.evaluate(() => {
      Storage.prototype.setItem = () => { throw new DOMException("storage full", "QuotaExceededError"); };
    });
    await page.getByRole("button", { name: "Load", exact: true }).click();
    await expect(page.getByRole("checkbox", { name: "Two-handing", exact: true })).not.toBeChecked();
    await expect(page.locator(".result-row")).toHaveCount(1);
    await expect(page.getByText(stale ? /results recomputed on current game data \(saved on vanilla:4:old:old\)\./
      : /saved results verified on current data/)).toBeVisible();
    await expect(page.getByText(/Comparison changes could not be saved/)).toBeVisible();
    expect(await page.evaluate(key => localStorage.getItem(key), stored.key)).toBe(stored.value);
  });
}

test("loads only the inputs of a stale build whose weapon no longer exists", async ({ page }) => {
  await page.goto("/");
  await page.getByRole("button", { name: "Search", exact: true }).click();
  await expect(page.getByText("4 ranked rows")).toBeVisible();
  await openSection(page, "Saved Builds");
  await page.getByRole("button", { name: "Save new", exact: true }).click();
  const stored = await page.evaluate(() => {
    const key = Object.keys(localStorage).find(key => key.startsWith("tarnisheds-arsenal.savedBuild.v2."))!;
    const preset = JSON.parse(localStorage.getItem(key)!);
    preset.dataVersion = "vanilla:4:old:old";
    preset.request.twoHanding = true;
    preset.selectedBuild.weaponName = "Removed Weapon";
    localStorage.setItem(key, JSON.stringify(preset));
    return { key, value: localStorage.getItem(key) };
  });
  const saved = page.getByRole("combobox", { name: "Saved", exact: true });
  const id = await saved.inputValue();
  await saved.selectOption("");
  await saved.selectOption(id);
  await page.getByRole("button", { name: "Load", exact: true }).click();
  await expect(page.getByText("Saved results could not be verified. Inputs are loaded; the original saved record is unchanged.")).toBeVisible();
  await expect(page.getByRole("checkbox", { name: "Two-handing", exact: true })).toBeChecked();
  await expect(page.locator(".result-row")).toHaveCount(0);
  expect(await page.evaluate(key => localStorage.getItem(key), stored.key)).toBe(stored.value);
});

test("recomputes comparison pins stored with older game data on startup", async ({ page }) => {
  await page.goto("/");
  await page.getByRole("button", { name: "Search", exact: true }).click();
  await expect(page.getByText("4 ranked rows")).toBeVisible();
  await page.locator(".result-row").first().getByRole("button", { name: /^Compare / }).click();
  const key = "tarnisheds-arsenal.compareBench.v1.vanilla";
  const current = await page.evaluate(key => JSON.parse(localStorage.getItem(key)!), key);
  await page.evaluate(key => {
    const bench = JSON.parse(localStorage.getItem(key)!);
    bench.datasetVersion = "vanilla-1.17";
    bench.rows[0].ar.total = 999999;
    localStorage.setItem(key, JSON.stringify(bench));
  }, key);
  await page.reload();
  await expect(page.getByText(/^Recomputed your pinned comparison builds on current game data using your current class/)).toBeVisible();
  expect(await page.evaluate(key => JSON.parse(localStorage.getItem(key)!), key)).toEqual(current);
  expect(await page.evaluate(async () => {
    const { useDesktopStore } = await import("/src/lib/state.ts");
    return useDesktopStore.getState().compareBench;
  })).toEqual(current.rows);
});

test("saving with result locks disabled keeps them disabled after loading", async ({ page }) => {
  await page.goto("/");
  await page.getByRole("button", { name: "Search", exact: true }).click();
  await expect(page.getByText("4 ranked rows")).toBeVisible();
  await page.locator(".result-row").first().getByRole("button", { name: /^Lock / }).click();
  await openEditor(page, "Limits");
  const locks = page.getByRole("checkbox", { name: "Use stat locks", exact: true });
  await locks.uncheck();
  await openSection(page, "Saved Builds");
  await page.getByRole("button", { name: "Save new", exact: true }).click();
  await page.getByRole("button", { name: "Load", exact: true }).click();
  await openEditor(page, "Limits");
  await expect(locks).not.toBeChecked();
  const saved = await page.evaluate(() => {
    const key = Object.keys(localStorage).find((key) => key.startsWith("tarnisheds-arsenal.savedBuild.v2."))!;
    return JSON.parse(localStorage.getItem(key)!).request;
  });
  expect([saved.lockStr, saved.lockDex, saved.lockInt, saved.lockFai, saved.lockArc]).toEqual([null, null, null, null, null]);
});

test("a failed deletion reports the error and preserves a loadable build", async ({ page }) => {
  await page.goto("/");
  await openSection(page, "Saved Builds");
  await page.getByRole("button", { name: "Save new", exact: true }).click();
  await page.evaluate(() => {
    // eslint-disable-next-line @typescript-eslint/unbound-method -- saved only to be restored onto the prototype
    const write = Storage.prototype.setItem;
    Object.assign(window, { restoreStorage: () => { Storage.prototype.setItem = write; } });
    Storage.prototype.setItem = function (key, value) {
      if (key === "tarnisheds-arsenal.savedBuildIndex.v1") throw new DOMException("index quota exceeded", "QuotaExceededError");
      write.call(this, key, value);
    };
  });
  await page.getByRole("button", { name: "Delete", exact: true }).click();
  await page.getByRole("button", { name: "Confirm Delete", exact: true }).click();
  await expect(page.locator('.error-strip[role="alert"]')).toContainText("index quota exceeded");
  await page.evaluate(() => (window as unknown as { restoreStorage: () => void }).restoreStorage());
  await page.getByRole("button", { name: "Load", exact: true }).click();
  await expect(page.getByText("Loaded Build Preset; saved results verified on current data.", { exact: true })).toBeVisible();
  // Any other action disarms Delete, so it must be armed again.
  await expect(page.getByRole("button", { name: "Delete", exact: true })).toBeVisible();
  await page.getByRole("button", { name: "Delete", exact: true }).click();
  await page.getByRole("button", { name: "Confirm Delete", exact: true }).click();
  await expect(page.getByRole("combobox", { name: "Saved", exact: true })).toHaveValue("");
});

test("a Replace choice applies only to the pasted text it was made for", async ({ page }) => {
  await page.goto("/");
  await openSection(page, "Saved Builds");
  await page.getByRole("button", { name: "Save new", exact: true }).click();
  const saved = await page.evaluate(() => {
    const key = Object.keys(localStorage).find(key => key.startsWith("tarnisheds-arsenal.savedBuild.v2."))!;
    return JSON.parse(localStorage.getItem(key)!);
  });
  await page.locator(".saved-build-import summary").click();
  const text = page.getByRole("textbox", { name: "Import JSON or share text", exact: true });
  const conflict = page.getByRole("combobox", { name: "Conflict handling", exact: true });
  await text.fill(JSON.stringify(saved));
  await conflict.selectOption("replace");
  await text.fill(JSON.stringify({ ...saved, name: "Another paste" }));
  await expect(conflict).toHaveValue("copy");
  await page.getByRole("button", { name: "Import", exact: true }).click();
  await expect(page.getByText("Imported Another paste.", { exact: true })).toBeVisible();
  expect(await page.evaluate((key) => JSON.parse(localStorage.getItem(key)!).name, `tarnisheds-arsenal.savedBuild.v2.${saved.id}`))
    .toBe(saved.name);
});

test("an armed Delete lapses on its own, so a later click never confirms it unseen", async ({ page }) => {
  await page.clock.install();
  await page.goto("/");
  await openSection(page, "Saved Builds");
  await page.getByRole("button", { name: "Save new", exact: true }).click();
  await page.getByRole("button", { name: "Delete", exact: true }).click();
  await expect(page.getByRole("button", { name: "Confirm Delete", exact: true })).toBeVisible();
  await page.clock.fastForward(4_100);
  await expect(page.getByRole("button", { name: "Delete", exact: true })).toBeVisible();
  await page.getByRole("button", { name: "Delete", exact: true }).click();
  await expect(page.getByRole("button", { name: "Confirm Delete", exact: true })).toBeVisible();
  await expect(page.getByRole("combobox", { name: "Saved", exact: true })).not.toHaveValue("");
});

test("Convergence saves, updates and reloads the displayed Custom stats", async ({ page }) => {
  await page.goto("/");
  await page.getByRole("radio", { name: /Convergence/ }).click();
  await expect(page.getByText("Experimental model", { exact: true })).toBeVisible();
  await chooseClass(page, "Custom stats");
  await openSection(page, "Saved Builds");
  await page.getByRole("button", { name: "Save new", exact: true }).click();
  await expect(page.getByText("Saved Build Preset.", { exact: true })).toBeVisible();
  await page.getByRole("spinbutton", { name: "STR", exact: true }).fill("40");
  await page.getByRole("button", { name: REPLACE }).click();
  const total = Number(await page.getByRole("textbox", { name: "Stat total", exact: true }).inputValue());
  const saved = await page.evaluate(() => {
    const key = Object.keys(localStorage).find((key) => key.startsWith("tarnisheds-arsenal.savedBuild.v2."))!;
    return JSON.parse(localStorage.getItem(key)!);
  });
  expect(saved.request).toMatchObject({ profileId: "convergence", className: "Custom stats", characterLevel: total, strStat: 40 });
  await page.reload();
  await openSection(page, "Saved Builds");
  await page.getByRole("button", { name: "Load", exact: true }).click();
  await expect(page.getByRole("spinbutton", { name: "STR", exact: true })).toHaveValue("40");
  await expect(page.getByRole("textbox", { name: "Stat total", exact: true })).toHaveValue(String(total));
  await page.getByRole("button", { name: "Search", exact: true }).click();
  await expect(page.getByText("4 ranked rows")).toBeVisible();
});

test("Convergence saves, updates and reloads its class and level", async ({ page }) => {
  await page.goto("/");
  await page.getByRole("radio", { name: /Convergence/ }).click();
  await expect(page.getByText("Experimental model", { exact: true })).toBeVisible();
  await openSection(page, "Saved Builds");
  await page.getByRole("button", { name: "Save new", exact: true }).click();
  await expect(page.getByText("Saved Build Preset.", { exact: true })).toBeVisible();
  await page.getByRole("spinbutton", { name: "STR", exact: true }).fill("40");
  await page.getByRole("button", { name: REPLACE }).click();
  const saved = await page.evaluate(() => {
    const key = Object.keys(localStorage).find((key) => key.startsWith("tarnisheds-arsenal.savedBuild.v2."))!;
    return JSON.parse(localStorage.getItem(key)!);
  });
  // Retainer is level 9 with STR 14, so STR 40 needs 26 more levels.
  expect(saved.request).toMatchObject({ profileId: "convergence", className: "Retainer", characterLevel: 35, strStat: 40 });
  await page.reload();
  await openSection(page, "Saved Builds");
  await page.getByRole("button", { name: "Load", exact: true }).click();
  await expect(page.getByRole("spinbutton", { name: "STR", exact: true })).toHaveValue("40");
  await expect(page.getByRole("button", { name: "Class: Retainer" })).toBeVisible();
  await page.getByRole("button", { name: "Search", exact: true }).click();
  await expect(page.getByText("4 ranked rows")).toBeVisible();
});

for (const action of ["Save new", "Replace"]) {
  test(`${action} discards solved rows after inputs change`, async ({ page }) => {
    await page.goto("/");
    await page.getByRole("button", { name: "Search", exact: true }).click();
    await expect(page.getByText("4 ranked rows")).toBeVisible();
    await page.locator(".result-row").first().getByRole("button", { name: /^Compare / }).click();
    await openSection(page, "Saved Builds");
    if (action === "Replace") await page.getByRole("button", { name: "Save new", exact: true }).click();
    await page.getByRole("checkbox", { name: "Two-handing", exact: true }).check();
    await expect(page.getByText("Inputs changed", { exact: true })).toBeVisible();
    await page.getByRole("button", { name: action === "Replace" ? REPLACE : action, exact: action !== "Replace" }).click();
    await expect(page.getByText(/Inputs only; rerun search for current results/)).toBeVisible();
    const saved = await page.evaluate(() => {
      const key = Object.keys(localStorage).find((key) => key.startsWith("tarnisheds-arsenal.savedBuild.v2."))!;
      return JSON.parse(localStorage.getItem(key)!);
    });
    expect(saved).toMatchObject({ request: { twoHanding: true }, selectedBuild: null, compareTarget: null, compareBench: [] });
    await page.getByRole("button", { name: "Load", exact: true }).click();
    await expect(page.locator(".result-row")).toHaveCount(0);
    await page.getByRole("button", { name: "Search", exact: true }).click();
    await expect(page.getByText("4 ranked rows")).toBeVisible();
  });
}

for (const action of ["delete", "edit", "profile", "update"]) {
  test(`migration cannot overwrite a later ${action}`, async ({ page }) => {
    await page.goto("/");
    await page.getByRole("button", { name: "Search", exact: true }).click();
    await expect(page.getByText("4 ranked rows")).toBeVisible();
    await openSection(page, "Saved Builds");
    await page.getByRole("button", { name: "Save new", exact: true }).click();
    const original = await page.evaluate(() => {
      const key = Object.keys(localStorage).find((key) => key.startsWith("tarnisheds-arsenal.savedBuild.v2."))!;
      const preset = JSON.parse(localStorage.getItem(key)!);
      preset.dataVersion = "vanilla:4:old:old";
      localStorage.setItem(key, JSON.stringify(preset));
      return preset;
    });
    await page.reload();
    await page.evaluate(async () => {
      const modulePath = "/src/lib/api.ts";
      const { api } = await import(modulePath);
      const key = Object.keys(localStorage).find((key) => key.startsWith("tarnisheds-arsenal.savedBuild.v2."))!;
      const row = JSON.parse(localStorage.getItem(key)!).selectedBuild;
      api.solveBuild = (_base: unknown, _weapon: unknown, _affinity: unknown, _aow: unknown, signal: AbortSignal) => new Promise((resolve) => {
        Object.assign(window, { migrationSignal: signal, finishMigration: () => resolve(row) });
      });
    });
    await openSection(page, "Saved Builds");
    await page.getByRole("button", { name: "Migrate data", exact: true }).click();
    await page.waitForFunction(() => "finishMigration" in window);
    if (action === "delete") {
      await page.getByRole("button", { name: "Delete", exact: true }).click();
      await page.getByRole("button", { name: "Confirm Delete", exact: true }).click();
    } else if (action === "profile") {
      await page.getByRole("radio", { name: /Convergence/ }).click();
      await expect(page.getByText("Experimental model", { exact: true })).toBeVisible();
    } else {
      await page.getByRole("checkbox", { name: "Two-handing", exact: true }).check();
      if (action === "update") await page.getByRole("button", { name: REPLACE }).click();
    }
    await page.evaluate(async () => {
      if (!(window as unknown as { migrationSignal: AbortSignal }).migrationSignal.aborted) {
        throw new Error("Obsolete migration did not cancel its native request");
      }
      (window as unknown as { finishMigration: () => void }).finishMigration();
      await new Promise((resolve) => setTimeout(resolve, 0));
    });
    const saved = await page.evaluate((id) => localStorage.getItem(`tarnisheds-arsenal.savedBuild.v2.${id}`), original.id);
    if (action === "delete") {
      expect(saved).toBeNull();
      await expect(page.getByRole("combobox", { name: "Saved", exact: true })).toHaveValue("");
    } else if (action === "update") {
      expect(JSON.parse(saved!)).toMatchObject({ request: { twoHanding: true }, selectedBuild: null });
    } else {
      expect(JSON.parse(saved!)).toEqual(original);
      if (action === "edit") await expect(page.getByRole("checkbox", { name: "Two-handing", exact: true })).toBeChecked();
      else await expect(page.getByRole("radio", { name: /Convergence/ })).toHaveAttribute("aria-checked", "true");
    }
    await expect(page.getByText(/Migrated Build Preset/)).toHaveCount(0);
  });
}

test("failed migration stops further recomputations and keeps the original error", async ({ page }) => {
  await page.goto("/");
  await page.getByRole("button", { name: "Search", exact: true }).click();
  await expect(page.getByText("4 ranked rows")).toBeVisible();
  await page.locator(".result-row").nth(0).getByRole("button", { name: /^Compare / }).click();
  await page.locator(".result-row").nth(1).getByRole("button", { name: /^Compare / }).click();
  await openSection(page, "Saved Builds");
  await page.getByRole("button", { name: "Save new", exact: true }).click();
  const presetId = await page.evaluate(() => {
    const key = Object.keys(localStorage).find((key) => key.startsWith("tarnisheds-arsenal.savedBuild.v2."))!;
    const preset = JSON.parse(localStorage.getItem(key)!);
    preset.dataVersion = "vanilla:4:old:old";
    localStorage.setItem(key, JSON.stringify(preset));
    return preset.id;
  });
  await page.reload();
  await page.evaluate(async (id) => {
    const { api } = await import("/src/lib/api.ts");
    const preset = JSON.parse(localStorage.getItem(`tarnisheds-arsenal.savedBuild.v2.${id}`)!);
    const calls: Array<{ signal?: AbortSignal }> = [];
    api.solveBuild = (_base: unknown, _weapon: unknown, _affinity: unknown, _aow: unknown, signal?: AbortSignal) => {
      const call = calls.length;
      calls.push({ signal });
      if (call === 0) return Promise.resolve(preset.selectedBuild);
      if (call === 1) return Promise.reject(new Error("recompute failed"));
      return new Promise((_resolve, reject) => {
        signal?.addEventListener("abort", () => {
          Object.assign(window, { migrationSiblingAborted: true });
          reject(new DOMException("Calculation stopped.", "AbortError"));
        }, { once: true });
      });
    };
    Object.assign(window, { migrationCalls: calls, migrationSiblingAborted: false });
  }, presetId);
  await openSection(page, "Saved Builds");
  await page.getByRole("button", { name: "Migrate data", exact: true }).click();
  await expect(page.locator('.error-strip[role="alert"]')).toContainText("recompute failed");
  await expect.poll(() => page.evaluate(() => (window as unknown as { migrationCalls: Array<{ signal?: AbortSignal }> }).migrationCalls.length)).toBe(2);
  expect(await page.evaluate(() => (window as unknown as { migrationCalls: Array<{ signal?: AbortSignal }> }).migrationCalls.every(call => call.signal?.aborted))).toBe(true);
});
