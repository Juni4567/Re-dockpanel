import { describe, it, expect, vi } from "vitest";
import React from "react";
import { renderToString } from "react-dom/server";
import { copyTextToClipboard, useCopyToClipboard } from "../hooks/useCopyToClipboard";

interface StubClipboardEnv {
  clipboardWriteText?: (text: string) => Promise<void>;
  execCommandResult?: boolean | Error;
  appended: unknown[];
  removed: unknown[];
  selected: boolean;
  execCommands: string[];
}

function withStubbedGlobals<T>(
  opts: { clipboardWriteText?: (text: string) => Promise<void>; execCommandResult?: boolean | Error },
  fn: (env: StubClipboardEnv) => Promise<T>,
): Promise<T> {
  const prevNavDesc = Object.getOwnPropertyDescriptor(globalThis, "navigator");
  const prevDocDesc = Object.getOwnPropertyDescriptor(globalThis, "document");

  const env: StubClipboardEnv = {
    clipboardWriteText: opts.clipboardWriteText,
    execCommandResult: opts.execCommandResult,
    appended: [],
    removed: [],
    selected: false,
    execCommands: [],
  };

  const fakeTextarea = {
    value: "",
    style: {} as Record<string, string>,
    select: () => {
      env.selected = true;
    },
  };

  Object.defineProperty(globalThis, "navigator", {
    configurable: true,
    writable: true,
    value: opts.clipboardWriteText ? { clipboard: { writeText: opts.clipboardWriteText } } : {},
  });

  Object.defineProperty(globalThis, "document", {
    configurable: true,
    writable: true,
    value: {
      createElement: (tag: string) => {
        expect(tag).toBe("textarea");
        return fakeTextarea;
      },
      body: {
        appendChild: (node: unknown) => {
          env.appended.push(node);
          return node;
        },
        removeChild: (node: unknown) => {
          env.removed.push(node);
          return node;
        },
      },
      execCommand: (cmd: string) => {
        env.execCommands.push(cmd);
        if (opts.execCommandResult instanceof Error) {
          throw opts.execCommandResult;
        }
        return Boolean(opts.execCommandResult);
      },
    },
  });

  return fn(env).finally(() => {
    if (prevNavDesc) Object.defineProperty(globalThis, "navigator", prevNavDesc);
    else delete (globalThis as Record<string, unknown>).navigator;

    if (prevDocDesc) Object.defineProperty(globalThis, "document", prevDocDesc);
    else delete (globalThis as Record<string, unknown>).document;
  });
}

describe("useCopyToClipboard / copyTextToClipboard", () => {
  it("resolves true and removes textarea when execCommand('copy') returns true", async () => {
    const onError = vi.fn();
    await withStubbedGlobals({ execCommandResult: true }, async (env) => {
      const ok = await copyTextToClipboard("secret-token", onError);
      expect(ok).toBe(true);
      expect(env.selected).toBe(true);
      expect(env.execCommands).toEqual(["copy"]);
      expect(env.appended).toHaveLength(1);
      expect(env.removed).toEqual(env.appended);
      expect(onError).not.toHaveBeenCalled();
    });
  });

  it("resolves false, calls onError, and removes textarea when execCommand('copy') returns false", async () => {
    const onError = vi.fn();
    await withStubbedGlobals({ execCommandResult: false }, async (env) => {
      const ok = await copyTextToClipboard("secret-token", onError);
      expect(ok).toBe(false);
      expect(env.selected).toBe(true);
      expect(env.execCommands).toEqual(["copy"]);
      expect(env.appended).toHaveLength(1);
      expect(env.removed).toEqual(env.appended);
      expect(onError).toHaveBeenCalledTimes(1);
    });
  });

  it("resolves false, calls onError, and still removes textarea when execCommand('copy') throws", async () => {
    const onError = vi.fn();
    const boom = new Error("execCommand disallowed");
    await withStubbedGlobals({ execCommandResult: boom }, async (env) => {
      const ok = await copyTextToClipboard("secret-token", onError);
      expect(ok).toBe(false);
      expect(env.appended).toHaveLength(1);
      expect(env.removed).toEqual(env.appended);
      expect(onError).toHaveBeenCalledWith(boom);
    });
  });

  it("uses navigator.clipboard.writeText when available and returns false on rejection", async () => {
    const onError = vi.fn();
    const writeTextOk = vi.fn().mockResolvedValue(undefined);
    await withStubbedGlobals({ clipboardWriteText: writeTextOk }, async (env) => {
      const ok = await copyTextToClipboard("abc", onError);
      expect(ok).toBe(true);
      expect(writeTextOk).toHaveBeenCalledWith("abc");
      expect(env.appended).toHaveLength(0);
    });

    const denied = new Error("NotAllowedError");
    const writeTextFail = vi.fn().mockRejectedValue(denied);
    await withStubbedGlobals({ clipboardWriteText: writeTextFail }, async () => {
      const ok = await copyTextToClipboard("abc", onError);
      expect(ok).toBe(false);
      expect(onError).toHaveBeenCalledWith(denied);
    });
  });

  it("preserves useCopyToClipboard hook return shape", () => {
    let shape: ReturnType<typeof useCopyToClipboard> | null = null;
    function Probe() {
      shape = useCopyToClipboard({ timeoutMs: 1500 });
      return React.createElement("span", null, shape.copied ? "yes" : "no");
    }
    const html = renderToString(React.createElement(Probe));
    expect(html).toContain("no");
    expect(shape).not.toBeNull();
    expect(shape!.copied).toBe(false);
    expect(shape!.copiedKey).toBeNull();
    expect(shape!.isCopied()).toBe(false);
    expect(typeof shape!.copy).toBe("function");
  });
});
