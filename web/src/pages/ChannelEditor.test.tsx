import { fireEvent, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import ChannelEditor from "./ChannelEditor";
import { mockApi, renderAt } from "../test/harness";

afterEach(() => vi.unstubAllGlobals());

const base = (_m: string, p: string) => {
  if (p === "system/hardware")
    return { json: { sdi_ports: [{ id: "decklink:0:0", present: true, used_by: null }] } };
  if (p === "presets") return { json: { items: [] } };
  return undefined;
};

describe("editor de canal", () => {
  it("mostra o erro da API no campo certo e diz em que aba está", async () => {
    mockApi((m, p) =>
      m === "POST" && p === "channels"
        ? {
            status: 422,
            json: {
              code: "VALIDATION_FAILED",
              errors: [
                {
                  field: "video.bitrate_kbps",
                  code: "OUT_OF_RANGE",
                  message: "Use até 80000 kbit/s",
                },
              ],
            },
          }
        : base(m, p),
    );
    renderAt(<ChannelEditor />, {
      path: "/canais/novo",
      route: "/canais/novo",
      perms: ["channel.write"],
    });
    fireEvent.change(await screen.findByLabelText("Nome do canal"), {
      target: { value: "Atalaia HD" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Criar canal" }));
    expect(
      await screen.findByText(/Corrija os campos marcados: 1 problema \(Vídeo\)/),
    ).toBeInTheDocument();
    fireEvent.mouseDown(screen.getByRole("tab", { name: /^Vídeo.*1 erro/ }));
    const field = await screen.findByLabelText("Taxa (kbit/s)");
    expect(field).toHaveAttribute("aria-invalid", "true");
    expect(screen.getByText("Use até 80000 kbit/s")).toBeInTheDocument();
  });

  it("cria o canal com o nome digitado e vai para o detalhe", async () => {
    const calls = mockApi((m, p) =>
      m === "POST" && p === "channels" ? { status: 201, json: { id: "c9" } } : base(m, p),
    );
    renderAt(<ChannelEditor />, {
      path: "/canais/novo",
      route: "/canais/novo",
      perms: ["channel.write"],
    });
    fireEvent.change(await screen.findByLabelText("Nome do canal"), {
      target: { value: "Atalaia HD" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Criar canal" }));
    await waitFor(() => expect(screen.getByText("outra página")).toBeInTheDocument());
    const sent = calls.find((c) => c.method === "POST")!.body as {
      name: string;
      type: string;
      input: { sdi_port_id: string };
    };
    expect(sent.name).toBe("Atalaia HD");
    expect(sent.type).toBe("encoder");
    expect(sent.input.sdi_port_id).toBe("decklink:0:0");
  });
});

describe("editor com o canal no ar", () => {
  it("aplica só a saída nova, a quente, sem regravar o canal inteiro", async () => {
    const ch = {
      id: "c1",
      name: "Atalaia HD",
      type: "encoder",
      protected: false,
      autostart: true,
      version: 3,
      input: { kind: "sdi", sdi_port_id: "decklink:0:0" },
      config: { video: { codec: "h264", width: 640, height: 360, bitrate_kbps: 1500 } },
      outputs: [{ id: "o1", name: "Mux", kind: "udp", udp: { address: "239.1.1.1", port: 5000 } }],
      status: { state: "on_air" },
    };
    const calls = mockApi((m, p) => {
      if (m === "GET" && p === "channels/c1") return { json: ch };
      if (m === "POST" && p === "channels/c1/outputs") return { status: 201, json: {} };
      return base(m, p);
    });
    renderAt(<ChannelEditor />, {
      path: "/canais/c1/editar",
      route: "/canais/:id/editar",
      perms: ["channel.write"],
    });
    fireEvent.mouseDown(await screen.findByRole("tab", { name: /^Saídas/ }));
    fireEvent.change(await screen.findByLabelText("Tipo da nova saída"), {
      target: { value: "srt" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Adicionar saída" }));
    fireEvent.click(screen.getByRole("button", { name: "Salvar alterações" }));
    await waitFor(() => expect(screen.getByText("outra página")).toBeInTheDocument());
    const writes = calls.filter((c) => c.method !== "GET").map((c) => `${c.method} ${c.path}`);
    expect(writes).toEqual(["POST channels/c1/outputs"]);
    expect((calls.find((c) => c.method === "POST")!.body as { kind: string }).kind).toBe("srt");
  });
});
