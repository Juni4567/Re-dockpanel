import { describe, it, expect, vi, beforeEach } from "vitest";
import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import DesktopS3BackupCard, {
  saveDesktopS3Config,
  testDesktopS3Config,
} from "../components/DesktopS3BackupCard";

const { postMock, putMock } = vi.hoisted(() => ({
  postMock: vi.fn(),
  putMock: vi.fn(),
}));

vi.mock("../api", () => ({
  api: {
    get: vi.fn(),
    post: postMock,
    put: putMock,
  },
}));

describe("DesktopS3BackupCard", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    putMock.mockResolvedValue({ enabled: true, has_secret: true });
    postMock.mockResolvedValue({ ok: true, message: "Connected" });
  });

  it("renders S3/R2 offsite backup fields and saves/tests config", async () => {
    const sample = {
      enabled: true,
      auto_upload: true,
      endpoint: "https://acct.r2.cloudflarestorage.com",
      region: "auto",
      bucket: "agency-backups",
      prefix: "dockpanel",
      access_key_id: "AKIA123",
      secret_access_key: "",
      has_secret: true,
    };

    const html = renderToStaticMarkup(
      React.createElement(DesktopS3BackupCard, { initialConfig: sample })
    );
    expect(html).toContain("Cloudflare R2");
    expect(html).toContain("Windows DPAPI");
    expect(html).toContain("agency-backups");
    expect(html).toContain("Test Bucket");

    await saveDesktopS3Config(sample);
    expect(putMock).toHaveBeenCalledWith("/desktop/backups/s3-config", sample);

    await testDesktopS3Config(sample);
    expect(postMock).toHaveBeenCalledWith("/desktop/backups/s3-test", sample);
  });
});
