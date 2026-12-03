// @vitest-environment jsdom
import "@/lib/i18n";
import { act, createElement, Profiler } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import { usePresence } from "@/store/presence";
import { DiagnosticsDialog } from "./DiagnosticsDialog";

it("does not render a closed diagnostics dialog on presence changes", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const initial = usePresence.getState().map;
  const root = createRoot(document.createElement("div"));
  const onRender = vi.fn();
  try {
    await act(async () =>
      root.render(
        createElement(
          Profiler,
          { id: "diagnostics", onRender },
          createElement<NonNullable<Parameters<typeof DiagnosticsDialog>[0]>>(
            DiagnosticsDialog,
            { open: false },
          ),
        ),
      ),
    );
    expect(onRender).toHaveBeenCalled();
    const commits = onRender.mock.calls.length;

    await act(async () =>
      usePresence.setState({
        map: { "peer-account": { online: true, last_seen_secs: 0 } },
      }),
    );

    expect(onRender).toHaveBeenCalledTimes(commits);
  } finally {
    await act(async () => root.unmount());
    usePresence.setState({ map: initial });
    vi.unstubAllGlobals();
  }
});
