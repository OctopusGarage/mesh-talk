import i18n from "i18next";

// Backend IPC commands reject with a tagged CommandError ({ kind, message }) — see
// src-tauri/src/commands.rs. These helpers read it safely, falling back for plain
// string / Error rejections.

// Mirrors the Rust `CommandError` `kind` taxonomy (src-tauri/src/commands.rs). The
// legacy single-word kinds ("validation" / "authentication" / "service" / "network") are
// kept here only so older/handwritten rejections still type-check and route sensibly.
export type CommandErrorKind =
  | "totp-already-enabled"
  | "enrollment-expired"
  | "invalid-enrollment-code"
  | "authentication-required"
  | "authentication-canceled"
  | "link-no-direct-route"
  | "link-connection"
  | "link-timeout"
  | "link-rejected"
  | "link-upgrade-required"
  | "link-protocol"
  | "compatibility"
  | "peer-unknown"
  | "relay-unreachable"
  | "crypto"
  | "auth"
  | "authorization"
  | "storage-full"
  | "io"
  | "history-pending"
  | "not-started"
  | "invalid-input"
  | "internal"
  // legacy kinds (pre-taxonomy) — still accepted on the wire
  | "validation"
  | "authentication"
  | "service"
  | "network";

export interface CommandError {
  kind: CommandErrorKind;
  message: string;
}

export function isCommandError(e: unknown): e is CommandError {
  return (
    typeof e === "object" &&
    e !== null &&
    "kind" in e &&
    "message" in e &&
    typeof (e as Record<string, unknown>).message === "string"
  );
}

/** A human-readable message for any rejection (CommandError, Error, string, or unknown). */
export function errorMessage(e: unknown): string {
  if (isCommandError(e))
    return e.kind === "storage-full"
      ? i18n.t("files.storageFull", { defaultValue: e.message })
      : e.message;
  if (typeof e === "string") return e;
  if (e instanceof Error) return e.message;
  return "Something went wrong";
}

/** The error kind, when the rejection is a structured CommandError. */
export function errorKind(e: unknown): CommandErrorKind | null {
  return isCommandError(e) ? e.kind : null;
}

/** Errors which mean that an account cannot participate in the current protocol. */
export function isClientCompatibilityError(e: unknown): boolean {
  if (
    errorKind(e) === "compatibility" ||
    errorKind(e) === "link-upgrade-required"
  )
    return true;
  const message = errorMessage(e).toLowerCase();
  return (
    message.includes("compatible client") ||
    message.includes("updated client") ||
    message.includes("account invitation verification") ||
    message.includes("capability unavailable") ||
    message.includes("history paging")
  );
}

export function isVerificationCanceled(e: unknown): boolean {
  return errorKind(e) === "authentication-canceled";
}

// Coarse reason for a failed outgoing message. The backend now ships a structured
// CommandError `kind`, so we map from THAT first; keyword-sniffing the message is only a
// last-resort fallback for kinds the core can't split (e.g. `internal` from a flat
// file/channel error string) or for non-CommandError rejections. Keep this the single
// place that knows the error shape.
export type SendFailReason =
  | "file-too-large"
  | "peer-unknown" // the recipient/peer isn't known / not discovered / offline
  | "relay-unreachable" // the node/relay/network couldn't carry the message
  | "crypto" // encryption / key / session failure
  | "invalid-input"
  | "authorization"
  | "unknown";

export function sendFailReason(e: unknown): SendFailReason {
  if (/^(?:invalid input:\s*)?file too large(?:$|:)/i.test(errorMessage(e)))
    return "file-too-large";
  // 1) Map from the structured kind when the backend gave us one it can vouch for.
  switch (errorKind(e)) {
    case "peer-unknown":
      return "peer-unknown";
    case "relay-unreachable":
    case "network": // legacy
      return "relay-unreachable";
    case "crypto":
      return "crypto";
    case "invalid-input":
    case "validation":
      return "invalid-input";
    case "authorization":
    case "auth":
    case "authentication":
      return "authorization";
    // `io`, `not-started`, `auth`, `invalid-input`, `internal`, and the legacy
    // catch-all kinds carry no reliable send-cause on their own — fall through to
    // keyword-sniffing the message (covers `internal` file/channel error strings).
  }

  // 2) Fallback: sniff the message text.
  const msg = errorMessage(e).toLowerCase();
  if (/crypt|encrypt|decrypt|\bkey\b|ratchet|session|cipher/.test(msg))
    return "crypto";
  if (
    /unknown peer|no peer|peer not|not found|undiscovered|not discovered|no route|recipient|account not|offline/.test(
      msg,
    )
  )
    return "peer-unknown";
  if (
    /network|unreachable|connect|timed out|timeout|relay|post office|post-office|node down|not ready|not started|transport|send fail/.test(
      msg,
    )
  )
    return "relay-unreachable";
  return "unknown";
}
