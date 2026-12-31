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

describe("interface das saídas UDP (US-1.2)", () => {
  const nic = (name: string, role: string) => ({
    name,
    mac: null,
    addresses: [],
    speed_mbps: 1000,
    link: true,
    operstate: "up",
    role,
    present: true,
  });

  it("com papéis definidos, só oferece as interfaces de mídia", async () => {
    mockApi((m, p) =>
      p === "system/network"
        ? { json: { items: [nic("enp1s0", "management"), nic("enp2s0", "media")] } }
        : base(m, p),
    );
    renderAt(<ChannelEditor />, {
      path: "/canais/novo",
      route: "/canais/novo",
      perms: ["channel.write"],
    });
    fireEvent.mouseDown(await screen.findByRole("tab", { name: /^Saídas/ }));
    fireEvent.click(await screen.findByRole("button", { name: "Adicionar saída" }));
    const sel = await screen.findByRole("combobox", { name: "Interface de rede" });
    const opts = Array.from(sel.querySelectorAll("option")).map((o) => o.textContent);
    await waitFor(() => expect(opts).toContain("enp2s0 (mídia)"));
    expect(opts.some((o) => o?.startsWith("enp1s0"))).toBe(false);
  });

  it("sem papéis definidos, o campo continua livre", async () => {
    mockApi((m, p) =>
      p === "system/network" ? { json: { items: [nic("enp1s0", "unused")] } } : base(m, p),
    );
    renderAt(<ChannelEditor />, {
      path: "/canais/novo",
      route: "/canais/novo",
      perms: ["channel.write"],
    });
    fireEvent.mouseDown(await screen.findByRole("tab", { name: /^Saídas/ }));
    fireEvent.click(await screen.findByRole("button", { name: "Adicionar saída" }));
    expect(await screen.findByRole("textbox", { name: "Interface de rede" })).toBeInTheDocument();
  });
});

describe("validação enquanto digita (US-2.1)", () => {
  it("valor fora da faixa mostra o erro no campo e desabilita o botão; corrigido, libera", async () => {
    let bad = true;
    const calls = mockApi((m, p, body) => {
      if (m === "POST" && p === "channels/validate") {
        const kbps = (body as { config: { video: { bitrate_kbps: number } } }).config.video
          .bitrate_kbps;
        bad = kbps > 80000;
        return bad
          ? {
              status: 422,
              json: {
                code: "VALIDATION_FAILED",
                errors: [
                  {
                    field: "video.bitrate_kbps",
                    code: "OUT_OF_RANGE",
                    message: "Use de 1000 a 80000 kbit/s",
                  },
                ],
              },
            }
          : { json: { ok: true, warnings: [], capacity_warning: null } };
      }
      return base(m, p);
    });
    renderAt(<ChannelEditor />, {
      path: "/canais/novo",
      route: "/canais/novo",
      perms: ["channel.write"],
    });
    fireEvent.change(await screen.findByLabelText("Nome do canal"), {
      target: { value: "Atalaia HD" },
    });
    fireEvent.mouseDown(screen.getByRole("tab", { name: /^Vídeo/ }));
    fireEvent.change(await screen.findByLabelText("Taxa (kbit/s)"), {
      target: { value: "200000" },
    });
    expect(await screen.findByText("Use de 1000 a 80000 kbit/s")).toBeInTheDocument();
    expect(screen.getByLabelText("Taxa (kbit/s)")).toHaveAttribute("aria-invalid", "true");
    expect(screen.getByRole("button", { name: "Criar canal" })).toBeDisabled();

    fireEvent.change(screen.getByLabelText("Taxa (kbit/s)"), { target: { value: "12000" } });
    await waitFor(() => expect(screen.getByRole("button", { name: "Criar canal" })).toBeEnabled());
    expect(screen.queryByText("Use de 1000 a 80000 kbit/s")).toBeNull();
    expect(calls.some((c) => c.method === "POST" && c.path === "channels")).toBe(false);
  });
});

describe("perfil ISDB-Tb (ADR-007)", () => {
  it("ligado, pede as component tags e manda tudo no canal", async () => {
    const calls = mockApi((m, p) =>
      m === "POST" && p === "channels"
        ? { status: 201, json: { id: "ch_1" } }
        : m === "POST" && p === "channels/validate"
          ? { json: { ok: true, warnings: [], capacity_warning: null } }
          : base(m, p),
    );
    renderAt(<ChannelEditor />, {
      path: "/canais/novo",
      route: "/canais/novo",
      perms: ["channel.write"],
    });
    fireEvent.change(await screen.findByLabelText("Nome do canal"), {
      target: { value: "TV Atalaia HD" },
    });
    fireEvent.mouseDown(screen.getByRole("tab", { name: /^TS/ }));
    expect(screen.queryByLabelText("Component tag do vídeo")).toBeNull();
    expect(screen.queryByLabelText("PID da legenda ABNT")).toBeNull();
    fireEvent.click(await screen.findByLabelText("Perfil ISDB-Tb (mux Hitachi)"));
    fireEvent.change(screen.getByLabelText("Component tag do vídeo"), { target: { value: "0" } });
    fireEvent.change(screen.getByLabelText("PID do PCR"), { target: { value: "768" } });
    fireEvent.change(screen.getByLabelText("PID da legenda ABNT"), { target: { value: "278" } });
    fireEvent.change(screen.getByLabelText("Component tag da legenda"), {
      target: { value: "48" },
    });
    fireEvent.click(screen.getByLabelText("Repassar closed caption 608/708"));
    fireEvent.mouseDown(screen.getByRole("tab", { name: /^Áudio/ }));
    fireEvent.change(await screen.findByLabelText("Component tag"), { target: { value: "16" } });
    fireEvent.click(screen.getByRole("button", { name: "Criar canal" }));
    await waitFor(() =>
      expect(calls.some((c) => c.method === "POST" && c.path === "channels")).toBe(true),
    );
    const body = calls.find((c) => c.method === "POST" && c.path === "channels")!.body as {
      config: { ts: Record<string, unknown>; audio: Record<string, unknown>[] };
    };
    expect(body.config.ts.isdb_tb).toBe(true);
    expect(body.config.ts.video_component_tag).toBe(0);
    expect(body.config.ts.pcr_pid).toBe(768);
    expect(body.config.audio[0].component_tag).toBe(16);
    expect(body.config.ts.caption_pid).toBe(278);
    expect(body.config.ts.caption_component_tag).toBe(48);
  });

  it("importa da tabela do mux: escolhe o serviço e o canal fica com os PIDs e tags dele", async () => {
    const backup = {
      network_name: "TV ATALAIA",
      network_id: 2305,
      pat_version: 8,
      sdt_version: 8,
      services: [
        {
          name: "TV Atalaia HD",
          service_id: 8224,
          pmt_pid: 257,
          pcr_pid: 768,
          service_type: 1,
          layer: "B",
          one_seg: false,
          streams: [
            { name: "Video", pid: 273, stream_type: 27, component_tag: 0, kind: "video" },
            { name: "Audio 1", pid: 274, stream_type: 17, component_tag: 16, kind: "audio" },
            { name: "CC", pid: 278, stream_type: 6, component_tag: 48, kind: "caption" },
          ],
        },
      ],
    };
    const calls = mockApi((m, p) =>
      m === "POST" && p === "muxes/import-backup"
        ? { json: backup }
        : m === "POST" && p === "channels"
          ? { status: 201, json: { id: "ch_1" } }
          : m === "POST" && p === "channels/validate"
            ? { json: { ok: true, warnings: [], capacity_warning: null } }
            : base(m, p),
    );
    renderAt(<ChannelEditor />, {
      path: "/canais/novo",
      route: "/canais/novo",
      perms: ["channel.write"],
    });
    fireEvent.change(await screen.findByLabelText("Nome do canal"), {
      target: { value: "TV Atalaia HD" },
    });
    fireEvent.mouseDown(screen.getByRole("tab", { name: /^TS/ }));
    fireEvent.change(await screen.findByLabelText("Arquivo de backup do mux"), {
      target: { files: [new File(["<TableGenerator/>"], "b.xml")] },
    });
    fireEvent.change(await screen.findByLabelText("Serviço da tabela"), {
      target: { value: "0" },
    });
    expect(await screen.findByText(/Legenda ABNT no PID 278/)).toBeInTheDocument();
    expect(screen.getByLabelText("PID do PCR")).toHaveValue(768);
    expect(screen.getByLabelText("Perfil ISDB-Tb (mux Hitachi)")).toBeChecked();
    fireEvent.click(screen.getByRole("button", { name: "Criar canal" }));
    await waitFor(() =>
      expect(calls.some((c) => c.method === "POST" && c.path === "channels")).toBe(true),
    );
    const body = calls.find((c) => c.method === "POST" && c.path === "channels")!.body as {
      config: {
        ts: Record<string, unknown>;
        audio: Record<string, unknown>[];
        captions: Record<string, unknown>;
      };
    };
    expect(body.config.ts).toMatchObject({
      isdb_tb: true,
      service_id: 8224,
      pmt_pid: 257,
      video_pid: 273,
      pcr_pid: 768,
      video_component_tag: 0,
      caption_pid: 278,
      caption_component_tag: 48,
    });
    expect(body.config.audio[0]).toMatchObject({ pid: 274, component_tag: 16 });
    expect(body.config.captions.passthrough_608_708).toBe(true);
  });

  it("desligado, a aba de áudio não mostra component tag", async () => {
    mockApi((m, p) => base(m, p));
    renderAt(<ChannelEditor />, {
      path: "/canais/novo",
      route: "/canais/novo",
      perms: ["channel.write"],
    });
    fireEvent.mouseDown(await screen.findByRole("tab", { name: /^Áudio/ }));
    await screen.findByLabelText("PID");
    expect(screen.queryByLabelText("Component tag")).toBeNull();
  });
});

describe("sinal sem legenda", () => {
  it("a caixa zera o alarme de legenda ausente e esconde o tempo", async () => {
    const calls = mockApi((m, p) =>
      m === "POST" && p === "channels"
        ? { status: 201, json: { id: "ch_1" } }
        : m === "POST" && p === "channels/validate"
          ? { json: { ok: true, warnings: [], capacity_warning: null } }
          : base(m, p),
    );
    renderAt(<ChannelEditor />, {
      path: "/canais/novo",
      route: "/canais/novo",
      perms: ["channel.write"],
    });
    fireEvent.change(await screen.findByLabelText("Nome do canal"), {
      target: { value: "PGM" },
    });
    fireEvent.mouseDown(screen.getByRole("tab", { name: /^TS/ }));
    const box = await screen.findByLabelText(
      "Este sinal não tem legenda (não alarmar legenda ausente)",
    );
    expect(box).not.toBeChecked();
    expect(screen.getByLabelText("Alarme de legenda ausente após (s)")).toBeInTheDocument();
    fireEvent.click(box);
    expect(screen.queryByLabelText("Alarme de legenda ausente após (s)")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Criar canal" }));
    await waitFor(() =>
      expect(calls.some((c) => c.method === "POST" && c.path === "channels")).toBe(true),
    );
    const body = calls.find((c) => c.method === "POST" && c.path === "channels")!.body as {
      config: { captions: { absence_alarm_s: number } };
    };
    expect(body.config.captions.absence_alarm_s).toBe(0);
  });
});

describe("uso do processador", () => {
  it("o canal sai com o uso escolhido", async () => {
    const calls = mockApi((m, p) =>
      m === "POST" && p === "channels"
        ? { status: 201, json: { id: "ch_1" } }
        : m === "POST" && p === "channels/validate"
          ? { json: { ok: true, warnings: [], capacity_warning: null } }
          : base(m, p),
    );
    renderAt(<ChannelEditor />, {
      path: "/canais/novo",
      route: "/canais/novo",
      perms: ["channel.write"],
    });
    fireEvent.change(await screen.findByLabelText("Nome do canal"), {
      target: { value: "PGM" },
    });
    fireEvent.mouseDown(screen.getByRole("tab", { name: /^Vídeo/ }));
    const sel = await screen.findByLabelText("Uso do processador (sem GPU)");
    expect(sel).toHaveValue("normal");
    fireEvent.change(sel, { target: { value: "economico" } });
    fireEvent.click(screen.getByRole("button", { name: "Criar canal" }));
    await waitFor(() =>
      expect(calls.some((c) => c.method === "POST" && c.path === "channels")).toBe(true),
    );
    const body = calls.find((c) => c.method === "POST" && c.path === "channels")!.body as {
      config: { video: { cpu_usage: string } };
    };
    expect(body.config.video.cpu_usage).toBe("economico");
  });
});

describe("porta SDI de entrada no canal novo", () => {
  it("com Mini Monitor em 0 e Mini Recorder em 1, entra a Recorder", async () => {
    const ports = [
      {
        id: "decklink:0:0",
        model: "DeckLink Mini Monitor",
        present: true,
        used_by: null,
        input: false,
        output: true,
      },
      {
        id: "decklink:1:0",
        model: "DeckLink Mini Recorder",
        present: true,
        used_by: null,
        input: true,
        output: false,
      },
    ];
    const calls = mockApi((m, p) =>
      p === "system/hardware"
        ? { json: { sdi_ports: ports } }
        : m === "POST" && p === "channels"
          ? { status: 201, json: { id: "ch_1" } }
          : m === "POST" && p === "channels/validate"
            ? { json: { ok: true, warnings: [], capacity_warning: null } }
            : base(m, p),
    );
    renderAt(<ChannelEditor />, {
      path: "/canais/novo",
      route: "/canais/novo",
      perms: ["channel.write"],
    });
    const sel = await screen.findByLabelText("Porta SDI");
    await waitFor(() => expect(sel).toHaveValue("decklink:1:0"));
    // a lista da entrada não oferece a Monitor
    expect(screen.queryByRole("option", { name: /Mini Monitor/ })).toBeNull();
    fireEvent.change(screen.getByLabelText("Nome do canal"), {
      target: { value: "SDI CAM TESTE" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Criar canal" }));
    await waitFor(() =>
      expect(calls.some((c) => c.method === "POST" && c.path === "channels")).toBe(true),
    );
    const body = calls.find((c) => c.method === "POST" && c.path === "channels")!.body as {
      input: { sdi_port_id: string };
    };
    expect(body.input.sdi_port_id).toBe("decklink:1:0");
  });
});

describe("troca de tipo", () => {
  it("voltar para encoder escolhe uma porta de entrada, não de saída", async () => {
    const ports = [
      {
        id: "decklink:0:0",
        model: "DeckLink Mini Monitor",
        present: true,
        used_by: null,
        input: false,
        output: true,
      },
      {
        id: "decklink:1:0",
        model: "DeckLink Mini Recorder",
        present: true,
        used_by: null,
        input: true,
        output: false,
      },
    ];
    mockApi((m, p) => (p === "system/hardware" ? { json: { sdi_ports: ports } } : base(m, p)));
    renderAt(<ChannelEditor />, {
      path: "/canais/novo",
      route: "/canais/novo",
      perms: ["channel.write"],
    });
    const tipo = await screen.findByLabelText("Tipo");
    fireEvent.change(tipo, { target: { value: "transcoder" } });
    fireEvent.change(tipo, { target: { value: "encoder" } });
    await waitFor(() => expect(screen.getByLabelText("Porta SDI")).toHaveValue("decklink:1:0"));
  });
});

describe("saída SDI", () => {
  const ports = [
    {
      id: "decklink:0:0",
      model: "DeckLink Mini Monitor",
      present: true,
      used_by: null,
      input: false,
      output: true,
    },
    {
      id: "decklink:1:0",
      model: "DeckLink Mini Recorder",
      present: true,
      used_by: null,
      input: true,
      output: false,
    },
  ];

  it("transcoder não oferece SDI e explica que é no decoder", async () => {
    mockApi((m, p) => (p === "system/hardware" ? { json: { sdi_ports: ports } } : base(m, p)));
    renderAt(<ChannelEditor />, {
      path: "/canais/novo",
      route: "/canais/novo",
      perms: ["channel.write"],
    });
    fireEvent.change(await screen.findByLabelText("Tipo"), { target: { value: "transcoder" } });
    fireEvent.mouseDown(screen.getByRole("tab", { name: /^Saídas/ }));
    const kind = await screen.findByLabelText("Tipo da nova saída");
    expect([...(kind as HTMLSelectElement).options].map((o) => o.value)).not.toContain("sdi");
    expect(screen.getByText(/Saída SDI só existe no canal/)).toBeInTheDocument();
  });

  it("decoder: a saída SDI nova usa a Mini Monitor e o erro do tipo aparece", async () => {
    mockApi((m, p) =>
      p === "system/hardware"
        ? { json: { sdi_ports: ports } }
        : m === "POST" && p === "channels/validate"
          ? {
              status: 422,
              json: {
                code: "VALIDATION_FAILED",
                errors: [
                  {
                    field: "outputs[0].kind",
                    code: "INCOMPATIBLE",
                    message: "Só canais decoder têm saída SDI",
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
    fireEvent.change(await screen.findByLabelText("Tipo"), { target: { value: "decoder" } });
    fireEvent.mouseDown(screen.getByRole("tab", { name: /^Saídas/ }));
    fireEvent.change(await screen.findByLabelText("Tipo da nova saída"), {
      target: { value: "sdi" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Adicionar saída" }));
    expect(await screen.findByLabelText("Porta SDI")).toHaveValue("decklink:0:0");
    expect((await screen.findAllByText("Só canais decoder têm saída SDI")).length).toBeGreaterThan(
      0,
    );
  });
});

describe("legenda automática", () => {
  it("começa desligada e o canal sai com o modo escolhido", async () => {
    const calls = mockApi((m, p) =>
      m === "POST" && p === "channels"
        ? { status: 201, json: { id: "ch_1" } }
        : m === "POST" && p === "channels/validate"
          ? { json: { ok: true, warnings: [], capacity_warning: null } }
          : base(m, p),
    );
    renderAt(<ChannelEditor />, {
      path: "/canais/novo",
      route: "/canais/novo",
      perms: ["channel.write"],
    });
    fireEvent.change(await screen.findByLabelText("Nome do canal"), {
      target: { value: "PGM" },
    });
    fireEvent.mouseDown(screen.getByRole("tab", { name: /^TS, SCTE e legenda/ }));
    const sel = await screen.findByLabelText("Legenda automática (reconhecimento de fala)");
    expect(sel).toHaveValue("off");
    fireEvent.change(sel, { target: { value: "when_missing" } });
    fireEvent.click(screen.getByRole("button", { name: "Criar canal" }));
    await waitFor(() =>
      expect(calls.some((c) => c.method === "POST" && c.path === "channels")).toBe(true),
    );
    const body = calls.find((c) => c.method === "POST" && c.path === "channels")!.body as {
      config: { captions: { auto: string } };
    };
    expect(body.config.captions.auto).toBe("when_missing");
  });
});

describe("programa 1seg", () => {
  it("liga com os valores da tabela, mostra o PID em hexadecimal e a saída escolhe o 1seg", async () => {
    const calls = mockApi((m, p) =>
      m === "POST" && p === "channels"
        ? { status: 201, json: { id: "ch_1" } }
        : m === "POST" && p === "channels/validate"
          ? { json: { ok: true, warnings: [], capacity_warning: null } }
          : base(m, p),
    );
    renderAt(<ChannelEditor />, {
      path: "/canais/novo",
      route: "/canais/novo",
      perms: ["channel.write"],
    });
    fireEvent.change(await screen.findByLabelText("Nome do canal"), {
      target: { value: "TV Atalaia HD" },
    });
    fireEvent.mouseDown(screen.getByRole("tab", { name: /^1seg \(PIP\)/ }));
    fireEvent.click(await screen.findByLabelText("Gerar o programa 1seg (PIP) desta entrada"));
    expect(await screen.findByLabelText("PID do vídeo")).toHaveValue(641);
    expect(screen.getByText(/641 \(0x0281\)/)).toBeInTheDocument();
    fireEvent.change(screen.getByLabelText("Vídeo (kbit/s)"), { target: { value: "300" } });

    fireEvent.mouseDown(screen.getByRole("tab", { name: /^Saídas/ }));
    fireEvent.click(await screen.findByRole("button", { name: "Adicionar saída" }));
    fireEvent.change(await screen.findByLabelText("Programa"), { target: { value: "oneseg" } });
    fireEvent.click(screen.getByRole("button", { name: "Criar canal" }));
    await waitFor(() =>
      expect(calls.some((c) => c.method === "POST" && c.path === "channels")).toBe(true),
    );
    const body = calls.find((c) => c.method === "POST" && c.path === "channels")!.body as {
      config: { oneseg: { video_bitrate_kbps: number; pmt_pid: number } };
      outputs: { program?: string }[];
    };
    expect(body.config.oneseg.video_bitrate_kbps).toBe(300);
    expect(body.config.oneseg.pmt_pid).toBe(8136);
    expect(body.outputs[0].program).toBe("oneseg");
  });
});
