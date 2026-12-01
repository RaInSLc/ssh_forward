import { fireEvent, screen } from "@testing-library/react";

/** Submit through the form's visible interaction contract. */
export function clickSubmit(label: string) {
  if (label === "保存 Tunnel") {
    fireEvent.keyDown(screen.getByLabelText("名称 (用于标记区分)"), { key: "Enter" });
  } else {
    fireEvent.click(screen.getByRole("button", { name: label }));
  }
}
