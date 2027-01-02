import { Channel, invoke } from "@tauri-apps/api/core";
import { errorKind } from "../error";

export interface SensitiveCredential {
  password: string;
  current: () => boolean;
}
type Verification = (command: string) => Promise<SensitiveCredential | null>;
let verification: Verification | null = null;

/** The application supplies UI; low-level adapters never import stores or views. */
export function registerSensitiveVerification(verify: Verification) {
  verification = verify;
  return () => {
    if (verification === verify) verification = null;
  };
}

export async function invokeSensitive<T>(
  command: string,
  args: Record<string, unknown>,
  onInvitationEnd?: (authorized: boolean) => void,
  prepare?: () => Promise<void>,
): Promise<T> {
  // The prompt may outlive edits to the caller's objects. Never authorize those edits.
  const captured = structuredClone(args);
  // A channel belongs to one IPC call. In particular the host closes the
  // first channel when it requests password verification. Never clone it.
  const send = async (payload: Record<string, unknown>) => {
    let active = true;
    let failure: unknown;
    if (onInvitationEnd)
      payload.onInvitationEnd = new Channel<boolean>(onInvitationEnd);
    if (prepare) {
      payload.onPrepare = new Channel<number>(async (request) => {
        if (!active) return;
        let ready = false;
        try {
          await prepare();
          ready = true;
        } catch (error) {
          failure = error;
        }
        if (!active) return;
        // The originating command owns timeout and cancellation. Only the
        // request ID and readiness cross IPC, never the snapshot or its error.
        await invoke("finish_linking_preparation", { request, ready }).catch(
          (error) => {
            failure ??= error;
          },
        );
      });
    }
    try {
      return await invoke<T>(command, payload);
    } catch (error) {
      throw failure ?? error;
    } finally {
      active = false;
    }
  };
  const verify = verification;
  try {
    return await send({ ...captured });
  } catch (error) {
    if (errorKind(error) !== "authentication-required" || !verify) throw error;
    if (verification !== verify)
      throw {
        kind: "authentication-canceled",
        message: "Verification canceled",
      };
    const credential = await verify(command);
    if (!credential || verification !== verify || !credential.current())
      throw {
        kind: "authentication-canceled",
        message: "Verification canceled",
      };
    // Do not loop on incorrect credentials, or retain a reusable unlocked state.
    return send({ ...captured, password: credential.password });
  }
}
