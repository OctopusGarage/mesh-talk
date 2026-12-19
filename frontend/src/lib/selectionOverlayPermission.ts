import { watchDevicePermissions } from "./events";
import { create } from "zustand";
import {
  selectionOverlayPermission,
  type SelectionOverlayPermission,
} from "./api/selectionOverlayPermission";
import { startRecoveryRefresh } from "./recoveryRefresh";

interface OverlayPermissionState {
  permission: SelectionOverlayPermission | null;
  checking: boolean;
  requesting: boolean;
  refresh: () => Promise<void>;
  request: (current?: () => boolean) => Promise<void>;
}

let checkRequest: Promise<void> | null = null;
let askRequest: Promise<void> | null = null;

export const useSelectionOverlayPermission = create<OverlayPermissionState>(
  (set, get) => ({
    permission: null,
    checking: false,
    requesting: false,
    refresh: () => {
      if (checkRequest) return checkRequest;
      set({ checking: true });
      checkRequest = selectionOverlayPermission
        .check()
        .then((permission) => {
          set({ permission });
        })
        .catch(() => {
          set({
            permission: {
              status: "unknown",
              platform: "other",
              can_open_settings: false,
            },
          });
        })
        .finally(() => {
          checkRequest = null;
          set({ checking: false });
        });
      return checkRequest;
    },
    request: (current = () => true) => {
      if (askRequest) return askRequest;
      set({ requesting: true });
      askRequest = get()
        .refresh()
        .then(async () => {
          if (!current()) return;
          if (get().permission?.status === "granted") return;
          try {
            const permission = await selectionOverlayPermission.request();
            if (current()) set({ permission });
          } catch {
            if (current())
              set({
                permission: {
                  status: "unknown",
                  platform: "other",
                  can_open_settings: false,
                },
              });
          }
        })
        .finally(() => {
          askRequest = null;
          set({ requesting: false });
        });
      return askRequest;
    },
  }),
);

export function watchSelectionOverlayPermission() {
  const refresh = () => {
    void useSelectionOverlayPermission.getState().refresh();
  };
  const stop = startRecoveryRefresh(refresh, { intervalMs: null });
  const unsubscribe = watchDevicePermissions(refresh);
  refresh();
  return () => {
    unsubscribe();
    stop();
  };
}
