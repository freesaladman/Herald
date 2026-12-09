import { render, screen } from "@testing-library/react";
import { expect, it } from "vitest";
import { EyeIdle } from "./EyeIdle";

it("renders the decorative dither canvas", () => {
  render(<EyeIdle />);
  expect(screen.getByTestId("eye-idle")).toHaveClass("dither");
});
