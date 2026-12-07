import { render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import App from "./App";
import { mockApi } from "./test/harness";

afterEach(() => vi.unstubAllGlobals());

describe("entrada do painel", () => {
  it("servidor novo abre o assistente inicial", async () => {
    mockApi((_m, p) => (p === "setup" ? { json: { completed: false } } : undefined));
    render(<App />);
    expect(await screen.findByRole("heading", { level: 1 })).toHaveTextContent(/configura/i);
  });

  it("sem sessão abre o login", async () => {
    mockApi((_m, p) => {
      if (p === "setup") return { json: { completed: true } };
      if (p === "auth/me") return { status: 401, json: { code: "UNAUTHENTICATED" } };
      return undefined;
    });
    render(<App />);
    expect(await screen.findByLabelText(/usuário/i)).toBeInTheDocument();
    expect(screen.getByLabelText(/senha/i)).toBeInTheDocument();
  });
});
