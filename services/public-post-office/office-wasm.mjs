import { bytes } from "../../packages/web-protocol/envelope.js";

const uint32 = (value) => Number.isInteger(value) && value >= 0 && value <= 0xffffffff;

// Initialize once per host, before admitting requests. Never change verifier
// after an error or retry the surrounding custody transaction.
export function officeVerifier(binding, module) {
  binding.initSync({ module });
  if (
    typeof binding.phone_socket_action !== "function" ||
    typeof binding.pwa_origin_list_allowed !== "function" ||
    typeof binding.challenge_window_ms !== "function" ||
    typeof binding.challenge_attempt !== "function" ||
    typeof binding.challenge_lifetime_ms !== "function" ||
    typeof binding.office_request_text !== "function" ||
    typeof binding.custody_text !== "function" ||
    typeof binding.verify_certificate !== "function" ||
    typeof binding.classify_envelope !== "function" ||
    !binding.EnvelopeClass ||
    typeof binding.public_deposit !== "function" ||
    typeof binding.public_writer !== "function" ||
    typeof binding.public_phone_writer !== "function" ||
    typeof binding.verify_directory_announcement !== "function" ||
    typeof binding.presence_update !== "function" ||
    typeof binding.live_visit_allowed !== "function" ||
    typeof binding.live_sealed_allowed !== "function" ||
    typeof binding.mobile_record_limit !== "function" ||
    typeof binding.restore_alert_allowed !== "function" ||
    typeof binding.mobile_step !== "function" ||
    typeof binding.ceremony_allows !== "function" ||
    typeof binding.ceremony_lifetime_ms !== "function" ||
    typeof binding.alert_retry_ms !== "function" ||
    typeof binding.phone_route !== "function" ||
    typeof binding.public_retention_ms !== "function" ||
    typeof binding.account_route_limit !== "function" ||
    typeof binding.directory_max_rows !== "function" ||
    typeof binding.directory_entry_allowed !== "function" ||
    typeof binding.replace_live_permit !== "function" ||
    typeof binding.live_permit_matches !== "function" ||
    typeof binding.browser_mail_page_max_rows !== "function" ||
    typeof binding.browser_mail_page_allows !== "function"
  )
    throw Error("Incomplete office verifier");
  return {
    phoneSocketAction(action) {
      return typeof action === "string" && binding.phone_socket_action(action);
    },
    pwaOrigins(value) {
      if (typeof value !== "string" || !binding.pwa_origin_list_allowed(value)) return [];
      const list = value.split(",");
      try {
        return list.every((item) => new URL(item).origin === item) ? list : [];
      } catch {
        return [];
      }
    },
    officeRequestText: binding.office_request_text,
    custodyText(account, mailbox, id, cursor, expires) {
      return binding.custody_text(
        account,
        mailbox,
        id,
        String(cursor),
        String(expires),
      );
    },
    challengeWindowMs: binding.challenge_window_ms(),
    challengeAttempt(devices, attempts) {
      if (uint32(devices) && uint32(attempts))
        return binding.challenge_attempt(devices, attempts);
    },
    challengeLifetimeMs(total, scoped) {
      if (uint32(total) && uint32(scoped))
        return binding.challenge_lifetime_ms(total, scoped);
    },
    retentionMs: binding.public_retention_ms(),
    alertRetryMs: binding.alert_retry_ms,
    notesWriter: binding.notes_writer,
    availability: {
      reference: binding.availability_reference,
      lease: binding.verify_availability_lease,
      announcement: binding.verify_directory_announcement,
      participant: binding.verify_participant,
      participantReference: binding.participant_reference,
      grant: binding.verify_availability_grant,
    },
    presenceUpdate(now, expiry, current, active) {
      if (!Number.isSafeInteger(expiry) || expiry < 0 || !uint32(active)) return "Reject";
      const update = binding.presence_update(
        BigInt(Math.floor(now / 1000)), BigInt(expiry),
        current == null ? undefined : BigInt(current), active,
      );
      return binding.PresenceUpdate[update];
    },
    liveVisitAllowed(device, frame, now) {
      return typeof frame?.peer === "string" && typeof frame.visit === "string" &&
        Number.isSafeInteger(frame.expires) && frame.expires >= 0 &&
        binding.live_visit_allowed(device, frame.peer, frame.visit, BigInt(now), BigInt(frame.expires));
    },
    liveSealedAllowed: binding.live_sealed_allowed,
    mobileRecordLimit: binding.mobile_record_limit(),
    restoreAlertAllowed(disabled, revoked, writer, granted, paired) {
      return binding.restore_alert_allowed(
        disabled, revoked, binding.PublicWriter[writer], granted, paired,
      );
    },
    mobileStep(op, registered, push, response) {
      if (typeof op !== "string") return "BadRequest";
      return binding.MobileStep[binding.mobile_step(op, registered, push, response)];
    },
    ceremonyAllows(active, replacing) {
      return uint32(active) && binding.ceremony_allows(active, replacing);
    },
    ceremonyLifetimeMs: binding.ceremony_lifetime_ms(),
    phoneRoute(now, expiry, active) {
      if (active != null && !uint32(active)) return "Full";
      const action = binding.phone_route(
        BigInt(now),
        expiry == null ? undefined : BigInt(expiry),
        active,
      );
      return binding.PhoneRoute[action];
    },
    accountRouteLimit: binding.account_route_limit(),
    directoryMaxRows: binding.directory_max_rows(),
    directoryEntryAllowed(revision, data) {
      if (!Number.isSafeInteger(revision) || revision < 0 ||
          (data !== undefined && typeof data !== "string")) return false;
      return binding.directory_entry_allowed(
        BigInt(revision), data === undefined ? undefined : new TextEncoder().encode(data).length,
      );
    },
    replaceLivePermit: binding.replace_live_permit,
    livePermitMatches(answer, permit, frame, now) {
      return binding.live_permit_matches(
        answer, !!permit.invitation, permit.visit === frame.visit, BigInt(now), BigInt(permit.expires),
      );
    },
    mailPageScanLimit: binding.browser_mail_page_max_rows() + 1,
    mailPageAllows: binding.browser_mail_page_allows,
    verifyCertificate: binding.verify_certificate,
    publicWriter(accountBridge, scopedBridge, accountAccess) {
      return binding.PublicWriter[
        binding.public_writer(accountBridge, scopedBridge, accountAccess)
      ];
    },
    publicPhoneWriter(writer) {
      const role = binding.PublicWriter[writer];
      return Number.isInteger(role) && binding.public_phone_writer(role);
    },
    publicDeposit(now, expiry, usage, incoming, writer) {
      if (!uint32(incoming) || (usage && (!uint32(usage.n) || !uint32(usage.bytes))))
        return "Full";
      const action = binding.public_deposit(
        BigInt(now),
        expiry == null ? undefined : BigInt(expiry),
        usage?.n,
        usage?.bytes,
        incoming,
        writer === "ScopedBridge",
      );
      return binding.PublicDeposit[action];
    },
    envelopeClass(wire, mailbox) {
      if (wire.length > 65519 || !/^4d544633[a-f0-9]{56}$/.test(mailbox))
        return "Invalid";
      return binding.EnvelopeClass[binding.classify_envelope(wire, bytes(mailbox, 32))];
    },
  };
}
