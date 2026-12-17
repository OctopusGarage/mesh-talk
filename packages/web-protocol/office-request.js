import { contact, identityReply } from "./http.js";
// Every operation is explicitly directed to the selected post office.
import { hex, unhex, utf8, verify } from "./wire.js";

async function request(office, action, body) {
  const url = new URL(office.url);
  if (url.protocol !== "https:" || url.href !== url.origin + "/")
    throw Error("Enter an HTTPS origin for the post office");
  office.beforeRequest?.();
  const response = await contact(new URL("/v1/" + action, url), {
    method: "POST",
    cache: "no-store",
    credentials: "omit",
    redirect: "error",
    signal: office.signal
      ? AbortSignal.any([office.signal, AbortSignal.timeout(25000)])
      : AbortSignal.timeout(action === "watch" ? 25000 : 15000),
    referrerPolicy: "no-referrer",
    headers: {
      "Content-Type": "application/json",
      ...(action === "watch" ? { Connection: "close" } : {}),
    },
    body: JSON.stringify(body),
  });
  if (action === "identity") return identityReply(response);
  if (!response.ok)
    throw Object.assign(
      Error(
        response.status === 507
          ? "Post-office quota reached"
          : "Post office declined the request (" + response.status + ")",
      ),
      { status: response.status },
    );
  return response.json();
}
export async function checkOffice(office) {
  const key = unhex(office.key, 32);
  const client = hex(crypto.getRandomValues(new Uint8Array(32)));
  const { signature, accountAccess } = await request(office, "identity", {
    client,
  });
  if (
    !(await verify(
      key,
      unhex(signature, 64),
      utf8("mesh-talk-public-office-identity-v1\n" + client),
    ))
  )
    throw Error("Post-office identity changed");
  return accountAccess === true;
}
export async function mailProof(
  office,
  device,
  account,
  mailbox,
  action,
  value,
  readPage = false,
) {
  if (office.admit) await office.admit();
  const supportsAccounts = await checkOffice(office);
  if (office.accountOnly && !supportsAccounts) return;
  const pub = hex(
    new Uint8Array(
      await crypto.subtle.exportKey("raw", device.signing.publicKey),
    ),
  );
  const context = { device: pub, account, mailbox };
  if (device.certificate)
    context.certificate = hex(device.certificate.signature);
  if (action === "apply") context.apply = true;
  const {
    nonce,
    accountAccess,
    directory,
    readPage: supported,
    events,
    multi,
    watch,
  } = await request(office, "challenge", context);
  if (office.accountOnly && accountAccess !== true) return;
  if (action === "events" && events !== 1) return;
  if (action === "events") office.multiplex?.(multi === 1);
  if (action === "read")
    office.capability?.(
      watch === 1 ? "watch" : events === 1 ? "events" : undefined,
    );
  if (action === "directory" && directory !== 1)
    throw Error("Directory unavailable");
  const batch = action === "read" && readPage && supported === 1;
  unhex(nonce, 32);
  const deposit = action === "deposit";
  const presence =
    action === "directory" ||
    action === "events" ||
    action === "mobile" ||
    action === "presence" ||
    action === "presence-bridge";
  const payload = presence
    ? hex(new Uint8Array(await crypto.subtle.digest("SHA-256", utf8(value))))
    : deposit
      ? hex(new Uint8Array(await crypto.subtle.digest("SHA-256", value)))
      : batch
        ? "page-v1:" + value
        : String(value);
  const signature = hex(
    new Uint8Array(
      await crypto.subtle.sign(
        "Ed25519",
        device.signing.privateKey,
        utf8(
          [
            "mesh-talk-public-office-v1",
            action,
            account,
            pub,
            mailbox,
            nonce,
            payload,
          ].join("\n"),
        ),
      ),
    ),
  );
  return {
    ...context,
    nonce,
    signature,
    ...(presence
      ? { packet: value }
      : deposit
        ? { event: hex(value) }
        : batch
          ? { after: value, batch: true }
          : { after: value }),
  };
}
export async function mailRequest(
  office,
  device,
  account,
  mailbox,
  action,
  value,
  readPage = false,
) {
  const proof = await mailProof(
    office,
    device,
    account,
    mailbox,
    action,
    value,
    readPage,
  );
  if (office.accountOnly && !proof) return;
  const result = await request(office, action, proof);
  if (office.accountOnly && !Array.isArray(result?.items))
    throw Error("Invalid post-office page");
  if (action === "read" && readPage) {
    if (
      !Array.isArray(result.items) ||
      result.items.length > (proof.batch ? 8 : 1) ||
      (proof.batch &&
        (typeof result.more !== "boolean" ||
          (result.more && !result.items.length)))
    ) {
      throw Error("Invalid post-office page");
    }
    if (!proof.batch)
      return { items: result.items, more: result.items.length > 0 };
  }
  if (action === "deposit") {
    if (
      result.id !== hex(value.subarray(0, 32)) ||
      !Number.isSafeInteger(result.cursor) ||
      result.cursor <= 0 ||
      !Number.isSafeInteger(result.expires) ||
      result.expires <= Date.now() ||
      !(await verify(
        unhex(office.key, 32),
        unhex(result.signature, 64),
        utf8(
          [
            "mesh-talk-public-office-custody-v1",
            account,
            mailbox,
            result.id,
            result.cursor,
            result.expires,
          ].join("\n"),
        ),
      ))
    )
      throw Error("Invalid post-office custody receipt");
  }
  return result;
}
