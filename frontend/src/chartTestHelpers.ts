import { fireEvent, screen } from "@testing-library/react";

/** Picks a bar length in the first chart's 表示 menu (opening it when it is not open). */
export function pickBar(name: string) {
  if (!screen.queryByRole("radiogroup", { name: "足" })) fireEvent.click(screen.getAllByRole("button", { name: /^表示/ })[0]);
  fireEvent.click(screen.getByRole("radio", { name }));
}

/** Opens the menu of the first chart that has one (the price chart), unless it is open. */
export function openMenu() {
  if (!document.querySelector(".strategy-chart-menu")) fireEvent.click(screen.getAllByRole("button", { name: /^表示/ })[0]);
}
