import { AppSelect } from "@/components/ui/app-select";
import { DriveAvatar } from "./DriveAvatar";
import { WorkspacePanel } from "../WorkspacePanel";
import { DriveAudience } from "./DriveAudience";
import { DriveAccess } from "./DriveAccess";
import { useCallback, useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { save } from "@tauri-apps/plugin-dialog";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import {
  DialogHeader,
  DialogTitle,
  DialogDescription,
} from "@/components/ui/dialog";
import { isRefreshVisible } from "@/lib/recoveryRefresh";
import { watchDriveReview } from "./driveScheduling";
import { readWithDeadline } from "@/lib/readDeadline";
import { errorMessage } from "@/lib/error";

interface Props {
  owner: string;
  sharing?: boolean;
  listing?: { error: string; retry: () => void };
  entry?: { id: string; revision: number; name: string; shared?: boolean };
  targets: { id: string; label: string }[];
  close: (outcome: "cancel" | "created" | "saved") => void;
}
export function DriveLinks({
  owner,
  entry,
  targets,
  close,
  listing,
  sharing = true,
}: Props) {
  const { t } = useTranslation();
  const [link, setLink] = useState("");
  const [expiresAt, setExpiresAt] = useState(0);
  const [expired, setExpired] = useState(false);
  const [invalid, setInvalid] = useState<"used" | "linkUnavailable">();
  const unavailable = !!invalid || expired;
  const [query, setQuery] = useState("");
  const [verified, setVerified] = useState(true);
  const [once, setOnce] = useState(true);
  const [hours, setHours] = useState(24);
  const [recipient, setRecipient] = useState<string | null>();
  const valid =
    recipient === null ||
    (typeof recipient === "string" &&
      recipient.length > 0 &&
      targets.some((item) => item.id === "account/" + recipient));
  const [copied, setCopied] = useState(false);
  const [busy, working] = useState(false);
  const [accessReady, setAccessReady] = useState(false);
  const canCreate = valid && sharing && accessReady;
  const [error, fail] = useState("");
  const visit = useRef(Symbol());
  useEffect(() => {
    return () => {
      visit.current = Symbol();
    };
  }, []);
  // Match the publisher's exact grant without sending the URL to a read command.
  const fileId = entry?.id;
  const revision = entry?.revision;
  const checking = useRef<symbol | null>(null);
  const checked = useRef("");
  const checkLink = useCallback(
    async (copy: boolean) => {
      const started = visit.current;
      if (!isRefreshVisible() || checking.current === started) return;
      checking.current = started;
      setVerified(false);
      working(true);
      setCopied(false);
      fail("");
      try {
        const secret = link.split("#")[1];
        if (!secret) throw Error(t("meshDrive.linkUnavailable"));
        const bytes = await crypto.subtle.digest(
          "SHA-256",
          new TextEncoder().encode(secret),
        );
        const hash = Array.from(new Uint8Array(bytes), (b) =>
          b.toString(16).padStart(2, "0"),
        ).join("");
        const suffix = ":" + (recipient ?? "*") + ":" + hash;
        for (let offset = 0; started === visit.current; offset += 50) {
          if (!isRefreshVisible()) return;
          const page = await readWithDeadline(() =>
            invoke<{ access: [string, number | null][]; more: boolean }>(
              "owner_drive",
              { owner, action: { op: "access", id: fileId, revision, offset } },
            ),
          );
          if (started !== visit.current || !isRefreshVisible()) return;
          if (Date.now() >= expiresAt) {
            setExpired(true);
            return;
          }
          const match = page.access?.find(
            ([key]) =>
              key === (once ? "once" : "link") + suffix ||
              key === "used" + suffix,
          );
          if (match) {
            if (match[0].startsWith("used:")) {
              setInvalid("used");
              return;
            }
            if (match[1] === null || match[1] <= Date.now()) {
              setExpired(true);
              return;
            }
            setVerified(true);
            if (copy) {
              try {
                await navigator.clipboard.writeText(link);
                if (started === visit.current) setCopied(true);
              } catch {
                if (started === visit.current) fail(t("lanReview.copyFailed"));
              }
            }
            return;
          }
          if (!page.more || !page.access?.length) {
            setInvalid("linkUnavailable");
            return;
          }
        }
      } catch {
        if (started === visit.current) fail(t("common.loadFailed"));
      } finally {
        if (checking.current === started) {
          checking.current = null;
          working(false);
        }
      }
    },
    [owner, fileId, revision, expiresAt, link, once, recipient, t],
  );
  useEffect(() => {
    if (!link || !fileId || unavailable) return;
    const resume = checked.current === link;
    checked.current = link;
    const stop = watchDriveReview(
      expiresAt,
      () => setExpired(true),
      () => void checkLink(false),
      () => setVerified(false),
    );
    if (!isRefreshVisible()) setVerified(false);
    else if (resume && expiresAt > Date.now()) void checkLink(false);
    return stop;
  }, [link, fileId, expiresAt, unavailable, checkLink]);
  async function submit() {
    if (busy || (entry && !canCreate)) return;
    const started = visit.current;
    working(true);
    fail("");
    try {
      if (entry) {
        const expires = Date.now() + hours * 3600000;
        const result = await invoke<{ link: string }>("owner_drive", {
          owner,
          action: {
            op: "createLink",
            id: entry.id,
            revision: entry.revision,
            recipient,
            once,
            expires,
          },
        });
        // Only this keyed editor retains the issued URL across Activity visits.
        setVerified(true);
        setLink(result.link);
        setExpiresAt(expires);
        setExpired(expires <= Date.now());
      } else {
        const path = await save({});
        if (!path || started !== visit.current) return;
        await invoke("owner_drive_remote", {
          owner,
          source: "",
          device: "",
          action: { op: "openLink", link: link.trim(), path },
        });
        if (started === visit.current) close("saved");
      }
    } catch (e) {
      fail(errorMessage(e));
    } finally {
      working(false);
    }
  }
  if (entry && listing)
    return (
      <WorkspacePanel
        frame="wide"
        className="mx-auto max-w-2xl overflow-y-auto"
      >
        <DialogHeader>
          <DialogTitle>{t("meshDrive.createLink")}</DialogTitle>
          <DialogDescription role={listing.error ? "alert" : "status"}>
            {listing.error || t("meshDrive.loading")}
          </DialogDescription>
        </DialogHeader>
        {listing.error && (
          <Button onClick={listing.retry}>{t("common.retry")}</Button>
        )}
        <Button
          variant="outline"
          disabled={busy}
          onClick={() => close(link ? "created" : "cancel")}
        >
          {t("meshDrive.back")}
        </Button>
      </WorkspacePanel>
    );
  return (
    <WorkspacePanel
      frame="wide"
      className="mx-auto max-w-2xl overflow-y-auto"
      onEscapeKeyDown={(event) => {
        if (
          busy ||
          (event.target instanceof HTMLInputElement &&
            event.target.type === "search" &&
            event.target.value)
        )
          event.preventDefault();
      }}
    >
      <DialogHeader>
        <DialogTitle>
          {t(entry ? "meshDrive.createLink" : "meshDrive.openLink")}
        </DialogTitle>
        <DialogDescription>{t("meshDrive.linkInfo")}</DialogDescription>
      </DialogHeader>
      {busy && <p role="status">{t("meshDrive.loading")}</p>}
      <fieldset disabled={busy} className="grid min-w-0 gap-3 text-sm">
        {entry && (
          <>
            <strong className="break-all" title={entry.name}>
              {entry.name}
            </strong>
            {unavailable && link && (
              <div role="status">
                <p>{t("meshDrive." + (invalid ?? "linkExpired"))}</p>
                <Button
                  variant="outline"
                  onClick={() => {
                    setLink("");
                    setExpired(false);
                    setInvalid(undefined);
                    checked.current = "";
                    setExpiresAt(0);
                    setCopied(false);
                    setAccessReady(false);
                    fail("");
                  }}
                >
                  {t("meshDrive.createLink")}
                </Button>
              </div>
            )}
            {verified && !unavailable && !busy && !error && link && (
              <p>{t("meshDrive.shared")}</p>
            )}
            {link && verified && !copied && !unavailable && (
              <p>{t("meshDrive.linkLeave")}</p>
            )}
            {link && (
              <p className="break-all" role="status">
                <DriveAvatar
                  kind={recipient ? "account" : "bearer"}
                  id={recipient ?? "*"}
                />{" "}
                {recipient
                  ? (targets.find((t) => t.id === "account/" + recipient)
                      ?.label ?? recipient) +
                    " · " +
                    recipient.slice(-6)
                  : t("meshDrive.bearer")}{" "}
                ·{" "}
                {t("temporary.expires", {
                  date: new Date(expiresAt).toLocaleString(),
                })}{" "}
                {once && " · " + t("meshDrive.once")}
              </p>
            )}
            {!sharing && <p role="status">{t("earlyAccess.paused")}</p>}
            {!link && (
              <DriveAccess
                key={JSON.stringify([owner, entry.id, entry.revision])}
                readOnly
                onReady={setAccessReady}
                owner={owner}
                entry={entry}
                targets={targets}
                trash={false}
                working={working}
                onChange={() => {}}
                onClose={() => {}}
              />
            )}
          </>
        )}
        {entry && !link ? (
          <>
            <DriveAudience
              query={query}
              onQuery={setQuery}
              value={
                recipient === undefined
                  ? ""
                  : recipient
                    ? "account/" + recipient
                    : "bearer/*"
              }
              onChange={(id) =>
                setRecipient(
                  id === "bearer/*"
                    ? null
                    : id.startsWith("account/")
                      ? id.slice(8)
                      : undefined,
                )
              }
              choices={[
                { id: "bearer/*", label: t("meshDrive.bearer") },
                ...targets.filter((x) => x.id.startsWith("account/")),
              ]}
            />
            <label>
              {t("meshDrive.duration")}{" "}
              <AppSelect
                className="rounded-md border bg-background p-2"
                value={hours}
                onChange={(e) => setHours(Number(e.target.value))}
              >
                {[1, 24, 168].map((h) => (
                  <option key={h} value={h}>
                    {h} h
                  </option>
                ))}
              </AppSelect>
            </label>
            <label>
              <input
                type="checkbox"
                checked={once}
                onChange={(e) => setOnce(e.target.checked)}
              />{" "}
              {t("meshDrive.once")}
            </label>
          </>
        ) : (
          <Input
            aria-label={t(
              entry ? "meshDrive.createLink" : "meshDrive.openLink",
            )}
            placeholder="meshdrive://…"
            autoComplete="off"
            spellCheck={false}
            autoFocus
            readOnly={!!entry}
            disabled={unavailable || !verified}
            value={unavailable || !verified ? "" : link}
            onChange={(e) => setLink(e.target.value)}
            onFocus={(e) => e.target.select()}
          />
        )}
        {error && !unavailable && <p role="alert">{error}</p>}
        <div className="flex flex-wrap gap-2">
          {entry && link && (
            <Button
              disabled={unavailable}
              onClick={async () => {
                if (Date.now() >= expiresAt) {
                  setExpired(true);
                  return;
                }
                await checkLink(verified);
              }}
            >
              {t(
                !verified && error
                  ? "common.retry"
                  : copied && !unavailable
                    ? "lanReview.copied"
                    : "lanReview.copy",
              )}
            </Button>
          )}
          {(!entry || !link) && (
            <Button
              disabled={entry ? !canCreate : !link.trim()}
              onClick={() => void submit()}
            >
              {t(entry ? "meshDrive.createLink" : "meshDrive.openLink")}
            </Button>
          )}
          <Button
            variant="outline"
            onClick={() => close(entry && link ? "created" : "cancel")}
          >
            {t("meshDrive.back")}
          </Button>
        </div>
      </fieldset>
    </WorkspacePanel>
  );
}
