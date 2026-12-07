import { afterEach, describe, expect, it, vi } from "vitest";
import { ApiError, patch, post, setCsrf } from "./client";
import { mockApi } from "../test/harness";

afterEach(() => {
  vi.unstubAllGlobals();
  setCsrf(null);
});

describe("cliente da API", () => {
  it("acha a mensagem do campo pelo caminho exato ou por prefixo", () => {
    const e = new ApiError(422, {
      code: "VALIDATION_FAILED",
      errors: [
        { field: "outputs[1].srt.port", code: "OUT_OF_RANGE", message: "Porta entre 1 e 65535" },
        { field: "video.bitrate_kbps", code: "OUT_OF_RANGE", message: "Taxa alta demais" },
      ],
    });
    expect(e.fieldMessage("video.bitrate_kbps")).toBe("Taxa alta demais");
    expect(e.fieldMessage("outputs[1]")).toBe("Porta entre 1 e 65535");
    expect(e.fieldMessage("outputs[0]")).toBeUndefined();
  });

  it("manda CSRF nas escritas e If-Match com a versão", async () => {
    const calls = mockApi(() => ({ json: { ok: true } }));
    setCsrf("abc");
    await post("channels/x/actions/start");
    await patch("channels/x", { name: "n" }, 7);
    expect(calls[0].path).toBe("channels/x/actions/start");
    expect(calls[0].headers["X-Morfeu-CSRF"]).toBe("abc");
    expect(calls[1].headers["If-Match"]).toBe('"7"');
  });

  it("transforma problem+json em ApiError com código", async () => {
    mockApi(() => ({
      status: 409,
      json: { code: "VERSION_CONFLICT", detail: "Alguém mudou antes" },
    }));
    await expect(post("x")).rejects.toMatchObject({
      status: 409,
      code: "VERSION_CONFLICT",
      message: "Alguém mudou antes",
    });
  });
});
