import { renderHook } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { useCriticalAlert } from "./criticalAlert";
import type { Alarm } from "../api/types";

const a = (id: string, severity: Alarm["severity"]) => ({ id, severity }) as Alarm;

describe("alerta sonoro (US-9.1)", () => {
  it("toca quando um alarme crítico novo abre; não toca pelos que já estavam abertos", () => {
    const play = vi.fn();
    const { rerender } = renderHook(({ list }) => useCriticalAlert(list, true, play), {
      initialProps: { list: [a("1", "critical")] as Alarm[] | undefined },
    });
    expect(play).not.toHaveBeenCalled();
    rerender({ list: [a("1", "critical"), a("2", "major")] });
    expect(play).not.toHaveBeenCalled();
    rerender({ list: [a("1", "critical"), a("2", "major"), a("3", "critical")] });
    expect(play).toHaveBeenCalledTimes(1);
    rerender({ list: [a("1", "critical"), a("2", "major"), a("3", "critical")] });
    expect(play).toHaveBeenCalledTimes(1);
  });

  it("desligado, não toca", () => {
    const play = vi.fn();
    const { rerender } = renderHook(({ list }) => useCriticalAlert(list, false, play), {
      initialProps: { list: [] as Alarm[] | undefined },
    });
    rerender({ list: [a("9", "critical")] });
    expect(play).not.toHaveBeenCalled();
  });

  it("antes da primeira leitura não conta nada como novo", () => {
    const play = vi.fn();
    const { rerender } = renderHook(({ list }) => useCriticalAlert(list, true, play), {
      initialProps: { list: undefined as Alarm[] | undefined },
    });
    rerender({ list: [a("1", "critical")] });
    expect(play).not.toHaveBeenCalled();
  });
});
