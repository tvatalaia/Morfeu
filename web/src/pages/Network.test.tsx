import { fireEvent, screen, waitFor, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import Network from "./Network";
import { mockApi, renderAt } from "../test/harness";

afterEach(() => vi.unstubAllGlobals());

const nics = {
  items: [
    {
      name: "enp1s0",
      mac: "02:00:00:00:00:01",
      addresses: ["10.0.0.5/24"],
      speed_mbps: 1000,
      link: true,
      operstate: "up",
      role: "management",
      present: true,
    },
    {
      name: "enp2s0",
      mac: "02:00:00:00:00:02",
      addresses: [],
      speed_mbps: null,
      link: false,
      operstate: "down",
      role: "media",
      present: true,
    },
  ],
};

describe("Sistema → Rede", () => {
  it("mostra IP, velocidade, link e papel de cada interface", async () => {
    mockApi((_m, p) => (p === "system/network" ? { json: nics } : undefined));
    renderAt(<Network />, { perms: ["channel.write"] });
    const row = (await screen.findByText("enp1s0")).closest("tr")!;
    expect(within(row).getByText("10.0.0.5/24")).toBeInTheDocument();
    expect(within(row).getByText("1 Gbit/s")).toBeInTheDocument();
    expect(within(row).getByText("Gestão")).toBeInTheDocument();
    const media = screen.getByText("enp2s0").closest("tr")!;
    expect(within(media).getByText("Sem link")).toBeInTheDocument();
    // sem system.configure: só leitura
    expect(screen.queryByRole("combobox")).toBeNull();
  });

  it("o administrador muda o papel e vê o erro de quando tira a última de gestão", async () => {
    const calls = mockApi((m, p) => {
      if (p !== "system/network") return undefined;
      if (m === "PATCH")
        return {
          status: 409,
          json: {
            code: "LAST_MANAGEMENT_INTERFACE",
            title: "Deixe pelo menos uma interface de gestão: sem ela o painel fica inacessível",
          },
        };
      return { json: nics };
    });
    renderAt(<Network />, { perms: ["channel.write", "system.configure"] });
    const select = await screen.findByRole("combobox", { name: "Papel de enp1s0" });
    fireEvent.change(select, { target: { value: "media" } });
    fireEvent.click(screen.getByRole("button", { name: "Salvar papéis" }));
    await waitFor(() =>
      expect(calls.find((c) => c.method === "PATCH")?.body).toEqual({
        interfaces: [{ name: "enp1s0", role: "media" }],
      }),
    );
    expect(await screen.findByText(/pelo menos uma interface de gestão/)).toBeInTheDocument();
  });
});
