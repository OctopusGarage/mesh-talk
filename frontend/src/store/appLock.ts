import { create } from "zustand";
import { auth } from "@/lib/api";
import { errorMessage } from "@/lib/error";
import { useAuth } from "@/store/auth";
import { useChat } from "@/store/chat";
import { useCalls } from "@/store/calls";
import { stopGroupVoice } from "@/store/groupVoice";
import { useAvatars } from "@/store/avatars";
import { usePresence } from "@/store/presence";
import { useContactPolicy } from "@/store/contactPolicy";
import { usePrivacy } from "@/store/privacy";

interface AppLockState {
  locked: boolean;
  busy: boolean;
  error: string | null;
  lock: () => Promise<void>;
  refresh: (notified?: boolean) => Promise<void>;
  unlock: (password?: string) => Promise<void>;
}

function hideSensitiveState() {
  useAuth.setState((state) => ({ generation: state.generation + 1 }));
  useChat.getState().resetForLock();
  useAvatars.getState().setOwner(null);
  usePresence.getState().clear();
  useContactPolicy.getState().reset();
  usePrivacy.getState().reset();
  useCalls.getState().teardown();
  stopGroupVoice();
}

export const useAppLock = create<AppLockState>((set, get) => ({
  locked: false,
  busy: false,
  error: null,
  lock: async () => {
    if (get().locked || !useAuth.getState().user) return;
    useCalls.getState().hangup();
    stopGroupVoice(true);
    hideSensitiveState();
    set({ locked: true, busy: true, error: null });
    try {
      await auth.lock();
      set({ busy: false });
    } catch (error) {
      set({ locked: true, busy: false, error: errorMessage(error) });
    }
  },
  refresh: async (notified = false) => {
    const { user, generation } = useAuth.getState();
    if (!user) return;
    if (notified) {
      if (!get().locked) hideSensitiveState();
      set({ locked: true });
      return;
    }
    try {
      const nativeOwner = await auth.lockStatus();
      if (
        nativeOwner &&
        generation === useAuth.getState().generation &&
        useAuth.getState().user?.id === user.id &&
        !get().busy
      ) {
        if (!get().locked) hideSensitiveState();
        set({ locked: true, busy: false });
      }
    } catch {
      // A missed notification plus an unavailable status must not uncover chat.
      if (
        generation === useAuth.getState().generation &&
        useAuth.getState().user?.id === user.id &&
        !get().locked &&
        !get().busy
      ) {
        hideSensitiveState();
        set({ locked: true, busy: false });
      }
    }
  },
  unlock: async (password) => {
    if (get().busy || !get().locked) return;
    const generation = useAuth.getState().generation;
    set({ busy: true, error: null });
    try {
      // A failed native lock never authorizes exposing the previous session.
      const nativeOwner = await auth.lockStatus();
      if (generation !== useAuth.getState().generation) return;
      if (nativeOwner && nativeOwner.id !== useAuth.getState().user?.id)
        throw new Error(
          "The active account changed. Reopen Mesh-Talk to continue.",
        );
      if (!nativeOwner) await auth.lock();
      if (generation !== useAuth.getState().generation) return;
      await auth.unlock(password);
      if (generation !== useAuth.getState().generation) return;
      set({ locked: false, busy: false });
    } catch (error) {
      set({ busy: false, error: errorMessage(error) });
    }
  },
}));
