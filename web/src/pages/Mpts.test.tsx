import { fireEvent, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import Mpts from "./Mpts";
import { mockApi, renderAt } from "../test/harness";

afterEach(() => vi.unstubAllGlobals());

const mux = {
  id: "m1",
  name: "Para o modulador",
  tsid: 1,
  onid: 1,
  pat_version: 0,
  sdt_version: 0,
  mux_rate_kbps: 5000,
  output: { address: "239.1.1.1", port: 5000 },
  desired_state: "running",
  version: 3,
  status: { state: "running", restarts: 0 },
  members: [
    {
      channel_id: "hd",
      channel_name: "HD",
      service_id: 1,
      pid_offset: 0,
      service_type: 1,
      routes: [
        { in_pid: 256, out_pid: 257 },
        { in_pid: 257, out_pid: 273, component_tag: 0 },
      ],
    },
    { channel_id: "one", channel_name: "1SEG", service_id: 2, pid_offset: 256, service_type: 1 },
  ],
};

const pids = [
  { label: "PMT", pid: 256, component_tag: null },
  { label: "Vídeo", pid: 257, component_tag: null },
  { label: "Áudio 1", pid: 258, component_tag: null },
];

const preview = {
  ok: true,
  channels: [
    { channel_id: "hd", name: "HD", service_id: 8224, pcr_with_video: true, pids },
    { channel_id: "one", name: "1SEG", service_id: 2, pcr_with_video: true, pids },
  ],
  services: [
    {
      channel_id: "hd",
      channel: "HD",
      service_id: 1,
      service_type: 1,
      pmt_pid: 257,
      pcr_pid: 273,
      streams: [
        { label: "PMT", in_pid: 256, out_pid: 257, component_tag: null },
        { label: "Vídeo", in_pid: 257, out_pid: 273, component_tag: 0 },
        { label: "Áudio 1", in_pid: 258, out_pid: null, component_tag: null },
      ],
    },
  ],
};

const backup = {
  network_name: "TV ATALAIA",
  network_id: 2305,
  pat_version: 8,
  sdt_version: 8,
  services: [
    {
      name: "TV Atalaia 1SEG",
      service_id: 8248,
      pmt_pid: 8136,
      pcr_pid: 512,
      service_type: 192,
      layer: "A",
      one_seg: true,
      streams: [
        { name: "Video 1SEG", pid: 641, stream_type: 27, component_tag: 129, kind: "video" },
        { name: "Audio 1SEG", pid: 643, stream_type: 17, component_tag: 131, kind: "audio" },
      ],
    },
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
      ],
    },
  ],
};

function api() {
  return mockApi((m, p) => {
    if (p === "muxes" && m === "GET") return { json: { items: [mux] } };
    if (p === "muxes/preview") return { json: preview };
    if (p === "muxes/import-backup") return { json: backup };
    if (p === "muxes/m1" && m === "PATCH") return { json: mux };
    return undefined;
  });
}

describe("MPTS → tabela de PIDs", () => {
  it("edita a tabela de um canal, vê a prévia e salva", async () => {
    const calls = api();
    renderAt(<Mpts />, { perms: ["preset.write", "channel.start_stop"] });
    expect(await screen.findByText("tabela (2)")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Editar tabelas" }));
    // as rotas gravadas viram linhas, com o áudio desmarcado
    const video = await screen.findAllByLabelText("PID de saída de Vídeo");
    expect(video[0]).toHaveValue("273");
    expect(screen.getAllByLabelText("Áudio 1 sai")[0]).not.toBeChecked();
    expect(await screen.findByText("Como vai sair")).toBeInTheDocument();
    expect(screen.getAllByText("não sai").length).toBeGreaterThan(0);
    expect(screen.getByText(/ao salvar, ele reinicia com a tabela nova/)).toBeInTheDocument();

    fireEvent.change(video[0], { target: { value: "300" } });
    fireEvent.click(screen.getAllByLabelText("Áudio 1 sai")[0]);
    fireEvent.change(screen.getAllByLabelText("Component tag de Áudio 1")[0], {
      target: { value: "16" },
    });
    fireEvent.change(screen.getByLabelText("TSID"), { target: { value: "2305" } });
    fireEvent.click(screen.getByRole("button", { name: "Salvar tabelas" }));
    await waitFor(() => expect(calls.some((c) => c.method === "PATCH")).toBe(true));
    const body = calls.find((c) => c.method === "PATCH")!.body as {
      tsid: number;
      members: { routes?: unknown[]; pid_offset?: number }[];
    };
    expect(body.tsid).toBe(2305);
    expect(body.members[0].routes).toEqual([
      { in_pid: 256, out_pid: 257 },
      { in_pid: 257, out_pid: 300, component_tag: 0 },
      { in_pid: 258, out_pid: 258, component_tag: 16 },
    ]);
    // o outro continua no deslocamento gravado
    expect(body.members[1]).toMatchObject({ pid_offset: 256 });
    expect(body.members[1].routes).toBeUndefined();
  });

  it("importa o backup do mux e preenche os canais pela tabela", async () => {
    const calls = api();
    renderAt(<Mpts />, { perms: ["preset.write"] });
    fireEvent.click(await screen.findByRole("button", { name: "Editar tabelas" }));
    await screen.findByText("Como vai sair");
    const file = new File(["<TableGenerator/>"], "backup.xml", { type: "text/xml" });
    fireEvent.change(screen.getByLabelText("Arquivo de backup do mux"), {
      target: { files: [file] },
    });
    expect(await screen.findByText(/Backup lido: TV ATALAIA, Network ID 2305/)).toBeInTheDocument();
    expect(screen.getByText(/a tabela usa o PCR no PID 768/)).toBeInTheDocument();
    expect(screen.getByLabelText("TSID")).toHaveValue("2305");
    expect(screen.getByLabelText("Versão da PAT")).toHaveValue("8");
    fireEvent.click(screen.getByRole("button", { name: "Salvar tabelas" }));
    await waitFor(() => expect(calls.some((c) => c.method === "PATCH")).toBe(true));
    const body = calls.find((c) => c.method === "PATCH")!.body as {
      onid: number;
      pat_version: number;
      members: {
        service_id: number;
        service_name: string;
        service_type: number;
        routes: unknown[];
      }[];
    };
    expect([body.onid, body.pat_version]).toEqual([2305, 8]);
    // o HD casa pelo Service ID do canal (8224); o 1SEG fica com o que sobra
    expect(body.members[0]).toMatchObject({ service_id: 8224, service_name: "TV Atalaia HD" });
    expect(body.members[0].routes).toEqual([
      { in_pid: 256, out_pid: 257 },
      { in_pid: 257, out_pid: 273, component_tag: 0 },
      { in_pid: 258, out_pid: 274, component_tag: 16 },
    ]);
    expect(body.members[1]).toMatchObject({ service_id: 8248, service_type: 192 });
    expect(calls.find((c) => c.path === "muxes/import-backup")!.body).toEqual({
      xml: "<TableGenerator/>",
    });
  });
});

describe("MPTS → 1seg do canal", () => {
  it("o canal com 1seg aparece duas vezes e cada membro leva o programa", async () => {
    const calls = mockApi((m, p) => {
      if (p === "muxes" && m === "GET") return { json: { items: [] } };
      if (p === "channels" && m === "GET")
        return {
          json: {
            items: [
              { id: "hd", name: "TV Atalaia HD", type: "encoder", state: "on_air", oneseg: true },
              { id: "sd", name: "Reserva", type: "encoder", state: "stopped" },
            ],
          },
        };
      if (p === "muxes/preview") return { json: { ok: true, channels: [], services: [] } };
      if (p === "muxes" && m === "POST") return { status: 201, json: { id: "m2" } };
      return undefined;
    });
    renderAt(<Mpts />, { perms: ["preset.write", "channel.read"] });
    fireEvent.click(await screen.findByRole("button", { name: "Novo MPTS" }));
    fireEvent.click(await screen.findByLabelText("TV Atalaia HD"));
    fireEvent.click(screen.getByLabelText("TV Atalaia HD — 1seg (PIP)"));
    // canal sem 1seg: uma opção só
    expect(screen.queryByLabelText("Reserva — 1seg (PIP)")).toBeNull();
    expect(await screen.findByText("2. TV Atalaia HD (1seg)")).toBeInTheDocument();
    fireEvent.change(screen.getByLabelText("Nome"), { target: { value: "Para o ISMUX" } });
    fireEvent.click(screen.getByRole("button", { name: "Criar MPTS" }));
    await waitFor(() =>
      expect(calls.some((c) => c.method === "POST" && c.path === "muxes")).toBe(true),
    );
    const body = calls.find((c) => c.method === "POST" && c.path === "muxes")!.body as {
      members: { channel_id: string; program: string; service_type: number }[];
    };
    expect(body.members).toEqual([
      expect.objectContaining({ channel_id: "hd", program: "main", service_type: 1 }),
      expect.objectContaining({ channel_id: "hd", program: "oneseg", service_type: 192 }),
    ]);
  });
});
