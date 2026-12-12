import { createElement } from "react";
import { createRoot } from "react-dom/client";
import { CallDialog } from "../src/features/chat/CallDialog";
import "../src/index.css";

/** Use the shipped playback UI rather than substituting a test-only player. */
export function mountCallDialog() {
  const container = document.createElement("div");
  document.body.append(container);
  createRoot(container).render(createElement(CallDialog));
}

export async function mountGroupVoice(
  self: string,
  peers: string[],
  group: string,
) {
  const { GroupVoiceControls, GroupVoiceEntry } =
    await import("../src/features/chat/GroupVoiceControls");
  const { applyChatCallSignal } =
    await import("../src/store/chatRuntimeEffects");
  const { useGroupVoice } = await import("../src/store/groupVoice");
  const container = document.createElement("div");
  document.body.append(container);
  createRoot(container).render(
    <>
      <GroupVoiceEntry
        group={group}
        self={self}
        owner={self}
        memberDevices={() => peers}
      />
      <GroupVoiceControls />
    </>,
  );
  return {
    signal: (from: string, payload: string) =>
      applyChatCallSignal({ from, payload }, self, []),
    idle: () => useGroupVoice.getState().active === null,
  };
}
