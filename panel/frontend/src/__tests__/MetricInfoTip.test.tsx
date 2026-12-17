import { describe, it, expect, vi } from "vitest";
import React from "react";
import { renderToString } from "react-dom/server";
// @ts-ignore -- @types/node is not in frontend devDependencies
import fs from "node:fs";
import { computePopoverPosition, InfoTip, MetricInfoTip } from "../components/FieldHelp";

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

describe("MetricInfoTip & InfoTip SSR", () => {
  it("renders MetricInfoTip button cleanly in SSR without throwing or warning", () => {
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

  it("renders InfoTip button cleanly in SSR without throwing or warning", () => {
    const errorSpy = vi.spyOn(console, "error").mockImplementation(() => {});
    try {
      const html = renderToString(
        React.createElement(InfoTip, { id: "sites.create.domain" })
      );
      expect(html).toContain('aria-label="More about Domain"');
      expect(html).toContain('aria-expanded="false"');
      expect(errorSpy).not.toHaveBeenCalled();
    } finally {
      errorSpy.mockRestore();
    }
  });

  it("constrains portalled MetricInfoTip and InfoTip height with scroll overflow", () => {
    const src = fs.readFileSync(new URL("../components/FieldHelp.tsx", import.meta.url), "utf-8") as string;
    const metricStart = src.indexOf("export function MetricInfoTip");
    expect(metricStart).toBeGreaterThan(-1);
    const metricSrc = src.slice(metricStart);
    expect(metricSrc).toContain("max-h-[calc(100vh-24px)] overflow-y-auto");
    const infoTipSrc = src.slice(src.indexOf("export function InfoTip"), metricStart);
    expect(infoTipSrc).toContain("createPortal");
    expect(infoTipSrc).toContain("max-h-[calc(100vh-24px)] overflow-y-auto");
  });
});
