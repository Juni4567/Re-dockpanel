import { describe, it, expect } from "vitest";
import { FRAMEWORK_PRESETS, resolveFrameworkPreset } from "../data/frameworkPresets";

describe("frameworkPresets", () => {
  it("provides pre-configured defaults for WordPress, Laravel, CodeIgniter, and Node.js", () => {
    expect(FRAMEWORK_PRESETS.wordpress.maxUploadMb).toBe(128);
    expect(FRAMEWORK_PRESETS.wordpress.phpMemoryMb).toBe(256);
    expect(FRAMEWORK_PRESETS.laravel.documentRootSubdir).toBe("public");
    expect(FRAMEWORK_PRESETS.codeigniter.documentRootSubdir).toBe("public");
    expect(FRAMEWORK_PRESETS.node.runtime).toBe("node");
    expect(FRAMEWORK_PRESETS.node.defaultAppCommand).toBe("npm start");
  });

  it("resolves preset profiles from runtime and phpPreset", () => {
    expect(resolveFrameworkPreset("php", "wordpress")?.id).toBe("wordpress");
    expect(resolveFrameworkPreset("php", "laravel")?.id).toBe("laravel");
    expect(resolveFrameworkPreset("php", "codeigniter")?.id).toBe("codeigniter");
    expect(resolveFrameworkPreset("node", null)?.id).toBe("node");
    expect(resolveFrameworkPreset("static", null)).toBeNull();
  });
});
