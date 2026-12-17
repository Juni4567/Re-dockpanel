import { describe, it, expect } from "vitest";
// @ts-ignore -- @types/node is not in frontend devDependencies
import fs from "node:fs";

const cssPath = new URL("../index.css", import.meta.url);
const css = fs.readFileSync(cssPath, "utf-8") as string;

/** Extract the body of the first CSS block matching `headerPattern` up to its matching `}`. */
function extractBlock(source: string, headerPattern: RegExp): string {
  const match = headerPattern.exec(source);
  if (!match) {
    throw new Error(`Block not found for pattern: ${headerPattern}`);
  }
  const openBraceIdx = source.indexOf("{", match.index);
  if (openBraceIdx === -1) {
    throw new Error(`Opening brace not found for pattern: ${headerPattern}`);
  }

  let depth = 0;
  let inComment = false;
  for (let i = openBraceIdx; i < source.length; i++) {
    const two = source.slice(i, i + 2);
    if (!inComment && two === "/*") {
      inComment = true;
      i++;
      continue;
    }
    if (inComment && two === "*/") {
      inComment = false;
      i++;
      continue;
    }
    if (inComment) continue;

    if (source[i] === "{") {
      depth++;
    } else if (source[i] === "}") {
      depth--;
      if (depth === 0) {
        return source.slice(openBraceIdx + 1, i);
      }
    }
  }

  throw new Error(`Unclosed block for pattern: ${headerPattern}`);
}

describe("theme CSS integrity (index.css)", () => {
  it("defines missing tokens in @theme", () => {
    const themeBlock = extractBlock(css, /^@theme\s*\{/m);
    for (const token of [
      "--color-warn-300",
      "--color-dark-750",
      "--color-danger-950",
      "--color-accent-950",
    ]) {
      expect(themeBlock).toMatch(new RegExp(`${token}\\s*:\\s*#[0-9a-fA-F]{6}`));
    }
  });

  it("defines matching light-theme overrides for the added tokens in arctic and clean", () => {
    for (const theme of ["arctic", "clean"]) {
      const block = extractBlock(css, new RegExp(`^\\[data-theme="${theme}"\\]\\s*\\{`, "m"));
      for (const token of [
        "--color-warn-300",
        "--color-dark-750",
        "--color-danger-950",
        "--color-accent-950",
      ]) {
        expect(block).toMatch(new RegExp(`${token}\\s*:\\s*#[0-9a-fA-F]{6}`));
      }
    }
  });

  it("contains no dead double-escaped attribute selectors", () => {
    expect(css).not.toMatch(/\\\\\/|\\\\\[/);
  });

  it("defines .scrollbar-none and .no-scrollbar utilities", () => {
    expect(css).toMatch(/\.scrollbar-none[\s\S]*scrollbar-width:\s*none/);
    expect(css).toMatch(/\.no-scrollbar[\s\S]*scrollbar-width:\s*none/);
    expect(css).toMatch(/\.scrollbar-none::-webkit-scrollbar[\s\S]*display:\s*none/);
    expect(css).toMatch(/\.no-scrollbar::-webkit-scrollbar[\s\S]*display:\s*none/);
  });

  it("places native select and placeholder base rules inside @layer base", () => {
    const layerBaseBlock = extractBlock(css, /^@layer base\s*\{/m);
    expect(layerBaseBlock).toContain("/* Native select */");
    expect(layerBaseBlock).toMatch(/\bselect\s*\{/);
    expect(layerBaseBlock).toMatch(/\bselect:focus\s*\{/);
    expect(layerBaseBlock).toMatch(/input::placeholder,\s+textarea::placeholder\s*\{/);

    const layerStart = css.search(/^@layer base\s*\{/m);
    const afterLayerBase = css.slice(layerStart + layerBaseBlock.length);
    expect(afterLayerBase).not.toMatch(/^\s*select\s*\{/m);
    expect(afterLayerBase).not.toMatch(/^\s*select:focus\s*\{/m);
  });

  it("preserves clean light-theme input borders, active buttons, and flat border-b dividers", () => {
    expect(css).toMatch(/\[data-theme="clean"\]\s+\[class\*="border-dark-"]:not\(:is\(input,\s*select,\s*textarea\)\)/);
    expect(css).toMatch(
      /\[data-theme="clean"\]\s+button\[class\*="border-dark-"\]:not\(\[aria-pressed="true"\]\):not\(\[aria-selected="true"\]\):not\(\[class\*="bg-rust-"\]\):not\(\[class\*="bg-accent-"\]\)/
    );
    expect(css).toMatch(
      /\[data-theme="clean"\]\s+main\s+\[class\*="border-dark-"\]:not\(\[class~="border-b"\]\)/
    );
  });

  it("provides light-theme contrast overrides for dark-only status classes", () => {
    for (const cls of [
      "text-emerald-300",
      "text-amber-300",
      "text-amber-200",
      "text-red-300",
      "text-sky-300",
      "text-violet-300",
      "text-indigo-300",
      "bg-red-950",
      "bg-emerald-950",
    ]) {
      expect(css).toContain(cls);
    }
    expect(css).toMatch(/:is\(\[data-theme="arctic"\],\s*\[data-theme="clean"\]\)\s+\[class\*="text-sky-300"\]:not\(\[class\*="hover:text-sky-300"\]\)[\s\S]*?#0369a1/);
    expect(css).toMatch(/:is\(\[data-theme="arctic"\],\s*\[data-theme="clean"\]\)\s+\[class\*="text-violet-300"\]:not\(\[class\*="hover:text-violet-300"\]\)[\s\S]*?#6d28d9/);
    expect(css).toMatch(/:is\(\[data-theme="arctic"\],\s*\[data-theme="clean"\]\)\s+\[class\*="text-indigo-300"\]:not\(\[class\*="hover:text-indigo-300"\]\)[\s\S]*?#4338ca/);
  });

  it("tightens clean-theme modal text, hover-tinted rust buttons, and terminal pre exclusions", () => {
    expect(css).toContain('[data-theme="clean"] .dp-modal p:not([class*="text-"])');
    expect(css).toContain('[data-theme="clean"] .dp-modal span:not([class*="text-"])');
    expect(css).toContain('button[class*="bg-rust-500"]:not([class*="hover:bg-rust-500"]):not([class*="bg-rust-500/"])');
    expect(css).toContain('[data-theme="clean"] code:not([data-surface="terminal"]):not([data-surface="terminal"] *)');
    expect(css).toContain('[data-theme="clean"] pre:not([data-surface="terminal"]):not([data-surface="terminal"] *)');
  });
});
