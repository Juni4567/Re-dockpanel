import { describe, it, expect } from "vitest";
import { isCommandPaletteShortcut } from "../components/CommandPalette";
import { getCommandShortcutLabel } from "../utils/desktop";

describe("CommandPalette shortcut helpers", () => {
  it("matches Ctrl+K and Cmd+K regardless of key case and rejects missing modifiers or other keys", () => {
    expect(isCommandPaletteShortcut({ key: "k", ctrlKey: true, metaKey: false })).toBe(true);
    expect(isCommandPaletteShortcut({ key: "K", ctrlKey: true, metaKey: false })).toBe(true);
    expect(isCommandPaletteShortcut({ key: "K", ctrlKey: false, metaKey: true })).toBe(true);
    expect(isCommandPaletteShortcut({ key: "k", ctrlKey: false, metaKey: true })).toBe(true);

    expect(isCommandPaletteShortcut({ key: "k", ctrlKey: false, metaKey: false })).toBe(false);
    expect(isCommandPaletteShortcut({ key: "j", ctrlKey: true, metaKey: false })).toBe(false);
    expect(isCommandPaletteShortcut({ key: "Escape", ctrlKey: false, metaKey: true })).toBe(false);
  });

  it("formats OS-aware command shortcut badge label", () => {
    expect(getCommandShortcutLabel("MacIntel")).toBe("⌘K");
    expect(getCommandShortcutLabel("Win32")).toBe("Ctrl K");
    expect(getCommandShortcutLabel("")).toBe("Ctrl K");
  });
});
