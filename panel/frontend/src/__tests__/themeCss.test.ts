import { describe, it, expect } from "vitest";
// @ts-ignore -- @types/node is not in frontend devDependencies
import fs from "node:fs";

const cssPath = new URL("../index.css", import.meta.url);
const css = fs.readFileSync(cssPath, "utf-8") as string;

function collectSourceFiles(dirUrl: URL): URL[] {
  const results: URL[] = [];
  const entries = fs.readdirSync(dirUrl, { withFileTypes: true }) as Array<{
    name: string;
    isDirectory: () => boolean;
  }>;
  for (const entry of entries) {
    if (entry.name === "__tests__" || entry.name === "node_modules") continue;
    const childUrl = new URL(entry.isDirectory() ? `${entry.name}/` : entry.name, dirUrl);
    if (entry.isDirectory()) {
      results.push(...collectSourceFiles(childUrl));
    } else if (entry.name.endsWith(".ts") || entry.name.endsWith(".tsx")) {
      results.push(childUrl);
    }
  }
  return results;
}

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

  it("defines matching light-theme overrides for the added tokens across all 4 light themes", () => {
    for (const theme of ["arctic", "clean", "sandstone", "paper"]) {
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

  it("defines all 12 themes with required palette tokens and --theme-glow-rgb", () => {
    const baseTheme = extractBlock(css, /^@theme\s*\{/m);
    expect(baseTheme).toMatch(/--theme-glow-rgb\s*:\s*\d+\s*,\s*\d+\s*,\s*\d+/);

    const themedIds = [
      "midnight",
      "ember",
      "clean-dark",
      "graphite",
      "nordic",
      "forest",
      "rosewood",
      "arctic",
      "clean",
      "sandstone",
      "paper",
    ];
    for (const theme of themedIds) {
      const block = extractBlock(css, new RegExp(`^\\[data-theme="${theme}"\\]\\s*\\{`, "m"));
      expect(block).toMatch(/--theme-glow-rgb\s*:\s*\d+\s*,\s*\d+\s*,\s*\d+/);
      expect(block).toMatch(/--status-dot-glow-rgb\s*:\s*\d+\s*,\s*\d+\s*,\s*\d+/);
      for (const token of [
        "--color-dark-950",
        "--color-dark-900",
        "--color-dark-800",
        "--color-dark-400",
        "--color-dark-50",
        "--color-rust-400",
        "--color-rust-500",
        "--color-rust-600",
        "--color-accent-400",
        "--color-accent-500",
        "--color-accent-600",
      ]) {
        expect(block).toMatch(new RegExp(`${token}\\s*:\\s*#[0-9a-fA-F]{6}`));
      }
    }

    for (const theme of ["graphite", "nordic", "forest", "rosewood", "sandstone", "paper"]) {
      const block = extractBlock(css, new RegExp(`^\\[data-theme="${theme}"\\]\\s*\\{`, "m"));
      for (const token of [
        "--color-warn-300",
        "--color-warn-400",
        "--color-warn-500",
        "--color-danger-300",
        "--color-danger-400",
        "--color-danger-500",
        "--color-danger-600",
        "--color-danger-950",
        "--dp-input-bg",
        "--dp-input-fg",
        "--dp-input-border",
      ]) {
        expect(block).toContain(token);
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
    expect(css).toMatch(
      /\[data-theme="clean"\]\s+\[class\*="border-dark-"]:not\(:is\(input,\s*select,\s*textarea,\s*button,\s*a,\s*label\)\)/
    );
    expect(css).toMatch(
      /\[data-theme="clean"\]\s+button\[class\*="border-dark-"\]:not\(\[aria-pressed="true"\]\):not\(\[aria-selected="true"\]\):not\(\[class\*="bg-rust-"\]\):not\(\[class\*="bg-accent-"\]\)/
    );
    expect(css).toMatch(
      /\[data-theme="clean"\]\s+main\s+\[class\*="border-dark-"\]:not\(\[class~="border-b"\]\)/
    );
  });

  it("drives shared light/dark overrides via [data-color-scheme] and --theme-glow-rgb", () => {
    expect(css).toContain(':root[data-color-scheme="light"]');
    expect(css).toContain(':root[data-color-scheme="dark"]');
    expect(css).toContain('[data-color-scheme="light"] [class*="bg-rust-500/20"][class*="text-rust-"]');
    expect(css).toContain('[data-color-scheme="light"] [class*="bg-accent-500/20"][class*="text-accent-"]');
    expect(css).toContain('[data-color-scheme="light"] [class*="border-rust-500"]');
    expect(css).toContain('[data-color-scheme="light"] .dp-modal');
    expect(css).toContain('[data-color-scheme="light"] .page-header');
    expect(css).toContain('[data-color-scheme="dark"] main [class*="bg-dark-800"][class*="border"]');
    expect(css).toContain("rgba(var(--theme-glow-rgb,");
    expect(css).not.toMatch(/text-emerald-300|text-sky-300|text-violet-300|text-indigo-300/);
  });

  it("tightens clean-theme modal text, hover-tinted rust buttons, and terminal pre exclusions", () => {
    expect(css).toContain('[data-theme="clean"] .dp-modal p:not([class*="text-"])');
    expect(css).toContain('[data-theme="clean"] .dp-modal span:not([class*="text-"])');
    expect(css).toContain('button[class*="bg-rust-500"]:not([class*="hover:bg-rust-500"]):not([class*="bg-rust-500/"])');
    expect(css).toContain('[data-theme="clean"] code:not([data-surface="terminal"]):not([data-surface="terminal"] *)');
    expect(css).toContain('[data-theme="clean"] pre:not([data-surface="terminal"]):not([data-surface="terminal"] *)');
  });

  it("has zero bg-white text-dark-50 contrast regressions across frontend source", () => {
    const files = collectSourceFiles(new URL("../", import.meta.url));
    expect(files.length).toBeGreaterThan(20);
    for (const fileUrl of files) {
      const content = fs.readFileSync(fileUrl, "utf-8") as string;
      expect(content, fileUrl.pathname).not.toMatch(/\bbg-white\b[^"\n]*\btext-dark-50\b|\btext-dark-50\b[^"\n]*\bbg-white\b/);
    }
  });
});
