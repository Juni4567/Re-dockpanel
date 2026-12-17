import { describe, it, expect, vi } from "vitest";
import React from "react";
import { renderToString } from "react-dom/server";
import { computePopoverPosition, MetricInfoTip } from "../components/FieldHelp";

describe("computePopoverPosition", () => {
  const panelSize = { width: 304, height: 180 };
  const viewport = { width: 1280, height: 800 };

  it("places below and left-aligned when space allows", () => {
    const pos = computePopoverPosition(
      { top: 100, bottom: 116, left: 200, right: 216 },
      viewport,
      panelSize
    );
    expect(pos).toEqual({
      top: 124,
      left: 200,
      placement: "bottom",
    });
  });

  it("flips upward when bottom overflows viewport and room exists above", () => {
    const pos = computePopoverPosition(
      { top: 640, bottom: 656, left: 200, right: 216 },
      viewport,
      panelSize
    );
    expect(pos).toEqual({
      top: 452,
      left: 200,
      placement: "top",
    });
  });

  it("clamps top to 12 when flipping upward would go above viewport top margin", () => {
    const pos = computePopoverPosition(
      { top: 185, bottom: 201, left: 200, right: 216 },
      { width: 1280, height: 320 },
      panelSize
    );
    expect(pos).toEqual({
      top: 12,
      left: 200,
      placement: "top",
    });
  });

  it("clamps left inside [12, viewport.width - panelSize.width - 12] near right edge", () => {
    const pos = computePopoverPosition(
      { top: 100, bottom: 116, left: 1220, right: 1236 },
      viewport,
      panelSize
    );
    expect(pos).toEqual({
      top: 124,
      left: 1280 - 304 - 12,
      placement: "bottom",
    });
  });

  it("clamps left to 12 near left edge and on narrow viewports", () => {
    const leftEdge = computePopoverPosition(
      { top: 100, bottom: 116, left: 2, right: 18 },
      viewport,
      panelSize
    );
    expect(leftEdge.left).toBe(12);

    const narrow = computePopoverPosition(
      { top: 100, bottom: 116, left: 24, right: 40 },
      { width: 280, height: 800 },
      panelSize
    );
    expect(narrow.left).toBe(12);
  });
});

describe("MetricInfoTip SSR", () => {
  it("renders button cleanly in SSR without throwing or warning", () => {
    const errorSpy = vi.spyOn(console, "error").mockImplementation(() => {});
    try {
      const html = renderToString(
        React.createElement(MetricInfoTip, { label: "X", description: "Y" })
      );
      expect(html).toContain('aria-label="Explain X"');
      expect(html).toContain('aria-expanded="false"');
      expect(errorSpy).not.toHaveBeenCalled();
    } finally {
      errorSpy.mockRestore();
    }
  });
});
