import { invokeSensitive } from "./sensitiveInvoke";
import { Channel, invoke } from "@tauri-apps/api/core";

/** Real-time call signaling: send an opaque WebRTC payload (SDP / "bye") to a specific
 * device (peer user_id). Device-addressed + ephemeral; inbound signals arrive as the
 * `call-signal` Tauri event (see store/calls.ts). */
export const calls = {
  pressure: (owner: string, uploadKib?: number) =>
    invoke<void>("report_call_pressure", {
      owner,
      congested: uploadKib !== undefined,
      uploadKib,
    }),
  iceServers: (owner: string) =>
    invoke<RTCIceServer[]>("call_ice_servers", { owner }),
  signal: (target: string, payload: string) =>
    invoke<void>("send_call_signal", { target, payload }),
};

export type LinkedAction =
  | {
      kind: "point";
      action: "move" | "down" | "up" | "secondary" | "wheel";
      x: number;
      y: number;
      delta: number;
    }
  | { kind: "key"; key: string; command: boolean };

export const grantHours = [1, 8, 24, 168, 0] as const;
export const sessionMinutes = [10, 30, 60, 240, 0] as const;
export type LinkedLimits = {
  windowHours: (typeof grantHours)[number];
  visitMinutes: (typeof sessionMinutes)[number];
};
export const defaultLimits: Readonly<LinkedLimits> = {
  windowHours: 8,
  visitMinutes: 10,
};

export const linkedInput = {
  verifyController: (owner: string, peer: string) =>
    invokeSensitive<void>("verify_linked_controller", { owner, peer }),
  watch: async (
    owner: string,
    stop: () => void,
    limits: LinkedLimits = defaultLimits,
  ) => {
    const invalidated = new Channel<void>();
    invalidated.onmessage = stop;
    const generation = await invoke<number>("watch_linked_display", {
      owner,
      invalidated,
      windowHours: limits.windowHours,
      visitMinutes: limits.visitMinutes,
    });
    return {
      generation,
      release: () => {
        void invoke("unwatch_linked_display", { generation }).catch(() => {});
      },
    };
  },
  authorize: (owner: string, peer: string, generation: number) =>
    invokeSensitive<string>("authorize_linked_input", {
      owner,
      peer,
      host: true,
      generation,
    }),
  deliver: (
    owner: string,
    packet: {
      token: string;
      peer: string;
      session: string;
      seq: number;
      at: number;
      input:
        | LinkedAction
        | { kind: "pulse" }
        | { kind: "begin"; width: number; height: number };
    },
  ) => invoke<void>("linked_input", { owner, packet }),
  end: (token: string, session: string | null = null) =>
    invoke<void>("end_linked_input", { token, session }).catch(() => {}),
};

export type SavedDesktop = {
  available: boolean;
  peer: string;
  count: number;
  minutes: LinkedLimits["visitMinutes"];
};
export const desktops = {
  saved: (owner: string, forget = false) =>
    invoke<SavedDesktop | null>("saved_desktop", { owner, forget }),
  remember: (owner: string, peer: string, minutes: number) =>
    invokeSensitive<SavedDesktop>("remember_desktop", { owner, peer, minutes }),
  open: (owner: string, peer: string, generation: number, index: number) =>
    invoke<{ token: string; width: number; height: number; count: number }>(
      "open_desktop",
      { owner, peer, generation, index },
    ),
  frame: (token: string) => invoke<ArrayBuffer>("desktop_frame", { token }),
};
