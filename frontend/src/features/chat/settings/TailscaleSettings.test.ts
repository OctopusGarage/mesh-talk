// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { chat, type TailscaleView } from "@/lib/api/chat";
import { setLanguage } from "@/lib/i18n";
import { TailscaleSettings } from "./TailscaleSettings";

const stopped: TailscaleView = {
  account: null,
  state: "Stopped",
  enabled: false,
  enrolled: false,
  mismatch: false,
  scope: "",
  bindings: [],
  contacts: [],
  network: null,
};
const running: TailscaleView = {
  ...stopped,
  account: "alice@example.test",
  state: "Running",
  enabled: true,
  enrolled: true,
  scope: "network",
  network: {
    id: "self",
    ips: ["100.64.0.1"],
    name: "local",
    truncated: false,
    peers: [{ id: "node", name: "Laptop", online: true }],
  },
  contacts: [{ name: "Alice", device: "device", fingerprint: "proof" }],
};
it("probes only an active binding on request and drops old path evidence on refresh", async () => {
  const binding = { peer: "node", device: "device", active: true };
  const bound = { ...running, bindings: [binding] };
  const call = vi.spyOn(chat, "embeddedTailscale").mockResolvedValue(bound);
  await render();
  expect(host.querySelector("summary")?.id).toBe("setting-embedded-tailscale");
  await open();
  expect(call).toHaveBeenCalledTimes(1);
  expect(host.textContent).not.toContain("DERP");
  for (const [kind, label, latency_ms, retried] of [
    ["direct", "Direct", 17, false],
    ["derp", "DERP", 17, true],
    ["peer_relay", "Peer relay", 17, false],
    ["status_timed_out", "Reading node status timed out", undefined, false],
    ["timed_out", "No probe reply within the time limit", undefined, true],
  ] as const) {
    const path = { kind, latency_ms, retried };
    call.mockResolvedValueOnce({ ...bound, bindings: [{ ...binding, path }] });
    await click("Test path");
    expect(call).toHaveBeenLastCalledWith("owner", {
      kind: "probe",
      scope: "network",
      peer: "node",
      device: "device",
    });
    expect(host.textContent).toContain(label);
    expect(host.textContent?.includes("17 ms")).toBe(latency_ms != null);
    expect(host.textContent?.includes("Second probe sent")).toBe(retried);
  }
  call.mockResolvedValueOnce({
    ...bound,
    bindings: [{ ...binding, active: false }],
  });
  await click("Refresh");
  expect(host.textContent).not.toContain("Test path");
  expect(host.textContent).not.toContain("No probe reply");
  expect(host.textContent).not.toContain("Second probe sent");
});
let root: Root;
let host: HTMLDivElement;
beforeEach(async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  await setLanguage("en");
  host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
});
afterEach(async () => {
  await act(async () => root.unmount());
  host.remove();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});
const render = async (owner = "owner") =>
  act(async () => root.render(createElement(TailscaleSettings, { owner })));
async function open() {
  const details = host.querySelector("details")!;
  await act(async () => {
    details.open = true;
    details.dispatchEvent(new Event("toggle"));
  });
}
async function click(name: string) {
  const button = Array.from(host.querySelectorAll("button")).find(
    (b) => b.textContent === name,
  );
  expect(button).toBeDefined();
  await act(async () => button!.click());
}
it("starts on explicit login, refreshes on return, confirms logout", async () => {
  const call = vi
    .spyOn(chat, "embeddedTailscale")
    .mockResolvedValueOnce(stopped)
    .mockResolvedValueOnce({
      ...stopped,
      state: "NeedsLogin",
      enabled: true,
      enrolled: true,
    })
    .mockResolvedValueOnce(running)
    .mockResolvedValue(stopped);
  await render();
  expect(call).not.toHaveBeenCalled();
  await open();
  await click("Sign in with Tailscale");
  expect(call).toHaveBeenLastCalledWith("owner", { kind: "login" });
  await act(async () => {
    window.dispatchEvent(new Event("focus"));
  });
  expect(host.textContent).toContain("100.64.0.1");
  expect(host.textContent).toContain("alice@example.test");
  await click("Sign out");
  expect(call).toHaveBeenCalledTimes(3);
  await click("Cancel");
  await click("Sign out");
  await click("Sign out");
  expect(call).toHaveBeenLastCalledWith("owner", { kind: "logout" });
  expect(host.textContent).not.toContain("100.64.0.1");
  expect(host.textContent).not.toContain("alice@example.test");
});
it("submits the displayed network and proof and allows removal of missing nodes", async () => {
  const call = vi
    .spyOn(chat, "embeddedTailscale")
    .mockResolvedValueOnce(running)
    .mockResolvedValueOnce({
      ...running,
      mismatch: true,
      bindings: [{ peer: "gone", device: "device", active: false }],
    })
    .mockResolvedValue(running);
  await render();
  await open();
  const fields = host.querySelectorAll("select");
  for (const field of fields) {
    await act(async () => {
      field.selectedIndex = 1;
      field.dispatchEvent(new Event("change", { bubbles: true }));
    });
  }
  await click("Bind");
  expect(call).toHaveBeenLastCalledWith("owner", {
    kind: "bind",
    peer: "node",
    device: "device",
    scope: "network",
    fingerprint: "proof",
  });
  expect(host.querySelector("select")).toBeNull();
  expect(host.textContent).toContain("gone");
  await click("Unbind");
  expect(call).toHaveBeenLastCalledWith("owner", {
    kind: "unbind",
    peer: "gone",
  });
});
it("ignores an earlier owner's late reply and keeps IPC errors private", async () => {
  let finish!: (v: TailscaleView) => void;
  const call = vi
    .spyOn(chat, "embeddedTailscale")
    .mockImplementationOnce(
      () =>
        new Promise((resolve) => {
          finish = resolve;
        }),
    )
    .mockRejectedValueOnce(new Error("sensitive"))
    .mockResolvedValue(stopped);
  await render();
  await open();
  await render("other");
  await act(async () => finish(running));
  expect(host.querySelector('[role="alert"]')).toBeTruthy();
  expect(host.textContent).not.toContain("sensitive");
  expect(host.textContent).not.toContain("100.64.0.1");
  await click("Refresh");
  expect(call).toHaveBeenLastCalledWith("other", { kind: "status" });
  expect(host.querySelector('[role="alert"]')).toBeNull();
});

it("uses reconnect after a crash without initiating browser sign-in", async () => {
  const call = vi
    .spyOn(chat, "embeddedTailscale")
    .mockResolvedValueOnce({
      ...stopped,
      state: "Error",
      enabled: true,
      enrolled: true,
    })
    .mockResolvedValue(running);
  await render();
  await open();
  await click("Reconnect");
  expect(call).toHaveBeenLastCalledWith("owner", { kind: "connect" });
  expect(host.textContent).toContain("alice@example.test");
  expect(call).toHaveBeenCalledTimes(2);
});
