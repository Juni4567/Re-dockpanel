import { describe, it, expect } from "vitest";
import React from "react";
import { renderToString } from "react-dom/server";
import Modal from "../components/Modal";
import Tabs, { TabPanel, resolveNextTabIndex } from "../components/Tabs";
import ConfirmDialog from "../components/ConfirmDialog";
import { normalizeFeedbackType } from "../hooks/useActionFeedback";

describe("Accessible Modal primitive", () => {
  it("renders nothing when closed", () => {
    const html = renderToString(
      React.createElement(Modal, {
        isOpen: false,
        onClose: () => {},
        title: "Hidden",
        children: React.createElement("p", null, "Body"),
      }),
    );
    expect(html).toBe("");
  });

  it("renders role=dialog, aria-modal, aria-labelledby, max-h-[90vh], and close button", () => {
    const html = renderToString(
      React.createElement(Modal, {
        isOpen: true,
        onClose: () => {},
        title: "Edit Resource",
        subtitle: "Update properties",
        titleId: "test-modal-title",
        size: "lg",
        footer: React.createElement("button", { type: "button" }, "Save"),
        children: React.createElement("p", null, "Dialog Body"),
      }),
    );
    expect(html).toContain('role="dialog"');
    expect(html).toContain('aria-modal="true"');
    expect(html).toContain('aria-labelledby="test-modal-title"');
    expect(html).toContain('id="test-modal-title"');
    expect(html).toContain("max-h-[90vh]");
    expect(html).toContain('aria-label="Close modal"');
    expect(html).toContain("Edit Resource");
    expect(html).toContain("Update properties");
    expect(html).toContain("Dialog Body");
    expect(html).toContain("Save");
  });

  it("supports alertdialog role and ariaLabel without header", () => {
    const html = renderToString(
      React.createElement(ConfirmDialog, {
        title: "Delete Site",
        label: "Are you sure?",
        onConfirm: () => {},
        onCancel: () => {},
      }),
    );
    expect(html).toContain('role="alertdialog"');
    expect(html).toContain('aria-modal="true"');
    expect(html).toContain('aria-label="Delete Site"');
    expect(html).toContain("max-h-[90vh]");
    expect(html).toContain("Cancel");
    expect(html).toContain("Confirm");
  });
});

describe("WAI-ARIA Tabs primitive & keyboard resolver", () => {
  it("renders tablist, tab roles, aria-selected, aria-controls, roving tabindex, and matching tabpanel", () => {
    const html = renderToString(
      React.createElement(
        React.Fragment,
        null,
        React.createElement(Tabs, {
          idPrefix: "demo",
          ariaLabel: "Demo sections",
          activeKey: "b",
          onChange: () => {},
          items: [
            { key: "a", label: "Alpha" },
            { key: "b", label: "Beta" },
            { key: "c", label: "Gamma", disabled: true },
          ],
        }),
        React.createElement(TabPanel, {
          idPrefix: "demo",
          tabKey: "b",
          active: true,
          children: React.createElement("div", null, "Beta Panel"),
        }),
        React.createElement(TabPanel, {
          idPrefix: "demo",
          tabKey: "a",
          active: false,
          children: React.createElement("div", null, "Alpha Panel"),
        }),
      ),
    );

    expect(html).toContain('role="tablist"');
    expect(html).toContain('aria-label="Demo sections"');
    expect(html).toContain('id="demo-tab-a"');
    expect(html).toContain('id="demo-tab-b"');
    expect(html).toContain('aria-controls="demo-panel-b"');
    expect(html).toContain('aria-selected="true"');
    expect(html).toContain('tabindex="0"');
    expect(html).toContain('tabindex="-1"');
    expect(html).toContain('id="demo-panel-b"');
    expect(html).toContain('role="tabpanel"');
    expect(html).toContain('aria-labelledby="demo-tab-b"');
    expect(html).toContain("Beta Panel");
    expect(html).not.toContain("Alpha Panel");
  });

  it("supports pill and segmented variants", () => {
    const pill = renderToString(
      React.createElement(Tabs, {
        ariaLabel: "Pill tabs",
        variant: "pill",
        activeKey: "one",
        onChange: () => {},
        items: [{ key: "one", label: "One" }],
      }),
    );
    expect(pill).toContain("bg-rust-500");

    const segmented = renderToString(
      React.createElement(Tabs, {
        ariaLabel: "Segmented tabs",
        variant: "segmented",
        activeKey: "one",
        onChange: () => {},
        items: [{ key: "one", label: "One" }],
      }),
    );
    expect(segmented).toContain("inline-flex");
    expect(segmented).toContain("overflow-x-auto");
  });

  it("resolves ArrowRight, ArrowLeft, Home, and End while wrapping and skipping disabled tabs", () => {
    const items = [
      { disabled: false },
      { disabled: true },
      { disabled: false },
      { disabled: false },
    ];
    expect(resolveNextTabIndex(0, "ArrowRight", items)).toBe(2);
    expect(resolveNextTabIndex(3, "ArrowRight", items)).toBe(0);
    expect(resolveNextTabIndex(2, "ArrowLeft", items)).toBe(0);
    expect(resolveNextTabIndex(0, "ArrowLeft", items)).toBe(3);
    expect(resolveNextTabIndex(2, "Home", items)).toBe(0);
    expect(resolveNextTabIndex(0, "End", items)).toBe(3);
    expect(resolveNextTabIndex(0, "Enter", items)).toBeNull();
    expect(resolveNextTabIndex(0, "ArrowRight", [])).toBeNull();
  });
});

describe("useActionFeedback normalization", () => {
  it("maps legacy banner types to canonical NotificationContext types", () => {
    expect(normalizeFeedbackType("success")).toBe("success");
    expect(normalizeFeedbackType("ok")).toBe("success");
    expect(normalizeFeedbackType("error")).toBe("error");
    expect(normalizeFeedbackType("danger")).toBe("error");
    expect(normalizeFeedbackType("warning")).toBe("warn");
    expect(normalizeFeedbackType("warn")).toBe("warn");
    expect(normalizeFeedbackType("info")).toBe("info");
    expect(normalizeFeedbackType("")).toBe("info");
  });
});
