import { render, screen } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { ApiError } from "../api/client";
import { ErrorNotice } from "./ui";

describe("aviso de erro", () => {
  it("com um problema só, mostra a mensagem dele e não o resumo", () => {
    const e = new ApiError(422, {
      detail: "1 campo inválido",
      errors: [
        {
          field: "channel",
          code: "CAPACITY_EXCEEDED",
          message: "CPU insuficiente: o canal precisa de ~4,2 núcleos",
        },
      ],
    });
    render(<ErrorNotice error={e} />);
    expect(screen.getByRole("alert")).toHaveTextContent(
      "CPU insuficiente: o canal precisa de ~4,2 núcleos",
    );
    expect(screen.queryByText("1 campo inválido")).toBeNull();
  });

  it("com vários, lista todos", () => {
    const e = new ApiError(422, {
      detail: "2 campos inválidos",
      errors: [
        { field: "a", code: "X", message: "Primeiro" },
        { field: "b", code: "X", message: "Segundo" },
      ],
    });
    render(<ErrorNotice error={e} />);
    expect(screen.getAllByRole("listitem").map((li) => li.textContent)).toEqual([
      "Primeiro",
      "Segundo",
    ]);
  });
});
