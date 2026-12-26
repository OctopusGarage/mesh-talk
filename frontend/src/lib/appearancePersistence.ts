import { create } from "zustand";
import { invoke } from "@tauri-apps/api/core";

type Choices = Record<string, string>;
export type AppearanceScope = { owner: string; account: string };
type Operation =
  | { kind: "read" }
  | { kind: "import"; values: Choices }
  | { kind: "edit" | "project" | "acknowledge"; key: string; value: string };
type Snapshot = { values: Choices; pending: string[] };

export const nativeAppearance = () =>
  typeof window !== "undefined" &&
  "isTauri" in window &&
  window.isTauri === true;

export function appearanceRequest(
  scope: AppearanceScope | null,
  operation: Operation,
) {
  return invoke<Snapshot>("local_appearance", {
    owner: scope?.owner ?? null,
    account: scope?.account ?? null,
    operation,
  });
}

export const publicChoice = (key: string, value: string) =>
  key === "language" ||
  key === "wallpaper_enabled" ||
  (key === "theme" && ["dark", "light", "oled"].includes(value));

const publicValues: Choices = {};
let boot: Promise<void> | null = null;
let saving = Promise.resolve();
const edited = new Set<string>();
let restoring = false;
export const restoringPublicAppearance = () => restoring;
export const savedPublicAppearance = () => ({ ...publicValues });

export function projectPublicAppearance(apply: () => void) {
  const previous = restoring;
  restoring = true;
  try {
    apply();
  } finally {
    restoring = previous;
  }
}

export async function reportAppearanceError(error: unknown) {
  const [{ useChat }, { errorMessage }] = await Promise.all([
    import("@/store/chat"),
    import("./error"),
  ]);
  useChat.setState({ error: errorMessage(error) });
}

export function rememberPublicChoice(key: string, value: string) {
  if (!nativeAppearance() || restoring || !publicChoice(key, value)) return;
  edited.add(key);
  publicValues[key] = value;
  saving = saving
    .then(() => appearanceRequest(null, { kind: "edit", key, value }))
    .then(
      () => {},
      (error) => {
        void reportAppearanceError(error);
      },
    );
}

export function restorePublicAppearance(
  legacy: Choices,
  apply: (key: string, value: string) => void,
) {
  if (!nativeAppearance()) return Promise.resolve();
  if (boot) return boot;
  const values = Object.fromEntries(
    Object.entries(legacy).filter(([key, value]) => publicChoice(key, value)),
  );
  boot = appearanceRequest(null, { kind: "import", values })
    .then((snapshot) => {
      restoring = true;
      try {
        for (const [key, value] of Object.entries(snapshot.values)) {
          if (!edited.has(key)) {
            publicValues[key] = value;
            apply(key, value);
          }
        }
      } finally {
        restoring = false;
      }
    })
    .catch((error) => {
      boot = null;
      throw error;
    });
  return boot;
}

export async function publicAppearanceReady() {
  await boot;
  await saving;
}

// Ephemeral feedback for the signed-in account only. Public startup defaults
// and linked-device publication have separate acknowledgement boundaries.
type AppearanceWrite =
  | {
      value: string;
      state: "saving";
    }
  | { value: string; state: "saved" }
  | { value: string; state: "failed"; error: string; retry: () => void };
export const useAppearanceWrites = create<{
  theme?: AppearanceWrite;
  language?: AppearanceWrite;
}>(() => ({}));
