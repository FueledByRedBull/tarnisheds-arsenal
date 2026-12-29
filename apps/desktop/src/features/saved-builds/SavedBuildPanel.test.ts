import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it, vi } from "vitest";
import { copyPresetShareText, ShareTextFallback } from "./SavedBuildPanel";

describe("SavedBuildPanel share text clipboard fallback", () => {
  it("returns true when clipboard.writeText succeeds", async () => {
    const writeText = vi.fn().mockResolvedValue(undefined);

    const ok = await copyPresetShareText("ta-v2:example", { writeText });

    expect(ok).toBe(true);
    expect(writeText).toHaveBeenCalledWith("ta-v2:example");
  });

  it("returns false when clipboard.writeText rejects or clipboard is unavailable", async () => {
    const writeText = vi.fn().mockRejectedValue(new Error("Permission denied"));

    await expect(copyPresetShareText("ta-v2:example", { writeText })).resolves.toBe(false);
    await expect(copyPresetShareText("ta-v2:example", undefined)).resolves.toBe(false);
  });

  it("renders a read-only selectable textarea with Share text label and Dismiss button", () => {
    const shareText = "ta-v2:abc123";
    const markup = renderToStaticMarkup(
      createElement(ShareTextFallback, { text: shareText, onDismiss: () => {} }),
    );

    expect(markup).toMatch(/readonly=""/i);
    expect(markup).toContain("Share text");
    expect(markup).toContain(shareText);
    expect(markup).toContain("Dismiss");
  });
});
