// @vitest-environment jsdom
import { createRoot } from "react-dom/client";
import { act, createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { expect, it } from "vitest";
import { Avatar } from "./avatar";

it("renders the provided photo with its accessible name and requested dimensions", () => {
  const html = renderToStaticMarkup(
    createElement(Avatar, {
      id: "alice",
      name: "Alice",
      src: "data:image/png;base64,AAAA",
      size: 48,
    }),
  );
  expect(html).toContain('alt="Alice"');
  expect(html).toContain('src="data:image/png;base64,AAAA"');
  expect(html).toContain('width="48"');
  expect(html).toContain('height="48"');
});

it("falls back to a stable identity glyph and uses the id when the name is empty", () => {
  const render = () =>
    renderToStaticMarkup(createElement(Avatar, { id: "alice", name: "" }));
  const html = render();
  expect(html).toContain("<svg");
  expect(html).toContain("alice");
  expect(html).not.toContain("<img");
  expect(render()).toBe(html);
});

it("keeps a mounted identity stable across parent renders and changes with its seed", async () => {
  const host = document.createElement("div");
  const root = createRoot(host);
  const draw = async (id: string) => {
    await act(() => root.render(createElement(Avatar, { id, name: "Chat" })));
    return host.querySelector("svg")!.innerHTML;
  };
  try {
    const original = await draw("alice");
    expect(
      host.querySelectorAll("svg circle, svg path").length,
    ).toBeLessThanOrEqual(3);
    expect(await draw("alice")).toBe(original);
    expect(await draw("bob")).not.toBe(original);
    expect(await draw("alice")).toBe(original);
  } finally {
    await act(() => root.unmount());
  }
});

it("falls back on decoding failure and tries a replacement photo", async () => {
  const host = document.createElement("div");
  const root = createRoot(host);
  const draw = (src: string) =>
    act(() =>
      root.render(
        createElement(Avatar, { id: "alice", name: "Alice", src, size: 42 }),
      ),
    );
  try {
    await draw("broken.png");
    await act(() => {
      host.querySelector("img")!.dispatchEvent(new Event("error"));
    });
    expect(host.querySelector("svg")?.getAttribute("width")).toBe("42");
    await draw("new.png");
    expect(host.querySelector("img")?.getAttribute("src")).toBe("new.png");
  } finally {
    await act(() => root.unmount());
  }
});
