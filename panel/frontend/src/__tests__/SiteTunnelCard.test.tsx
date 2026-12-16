import { describe, it, expect, vi, beforeEach } from "vitest";
import React from "react";
import { renderToString } from "react-dom/server";
import SiteTunnelCard, {
  startSiteTunnel,
  stopSiteTunnel,
} from "../components/SiteTunnelCard";

const { postMock } = vi.hoisted(() => ({
  postMock: vi.fn(),
}));

vi.mock("../api", () => ({
  api: {
    get: vi.fn(),
    post: postMock,
  },
}));

describe("SiteTunnelCard", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    postMock.mockResolvedValue({
      active: true,
      tunnel: {
        domain: "demo.test",
        public_url: "https://bright-river-42.trycloudflare.com",
        started_at: "2026-12-16T20:00:00Z",
        provider: "cloudflare-quick",
      },
    });
  });

  it("renders Share Live Link when inactive and active public URL when running", () => {
    const idleHtml = renderToString(
      React.createElement(SiteTunnelCard, {
        siteId: "s1",
        domain: "demo.test",
        initialStatus: { active: false },
      })
    );
    expect(idleHtml).toContain("Share Live Link");

    const activeHtml = renderToString(
      React.createElement(SiteTunnelCard, {
        siteId: "s1",
        domain: "demo.test",
        initialStatus: {
          active: true,
          tunnel: {
            domain: "demo.test",
            public_url: "https://bright-river-42.trycloudflare.com",
            started_at: "2026-12-16T20:00:00Z",
            provider: "cloudflare-quick",
          },
        },
      })
    );
    expect(activeHtml).toContain("https://bright-river-42.trycloudflare.com");
    expect(activeHtml).toContain("Stop Live Link");
    expect(activeHtml).toContain("Copy URL");
  });

  it("calls start and stop tunnel endpoints", async () => {
    const started = await startSiteTunnel("s1");
    expect(postMock).toHaveBeenCalledWith("/sites/s1/tunnel/start", {});
    expect(started.tunnel?.public_url).toBe("https://bright-river-42.trycloudflare.com");

    await stopSiteTunnel("s1");
    expect(postMock).toHaveBeenCalledWith("/sites/s1/tunnel/stop", {});
  });
});
