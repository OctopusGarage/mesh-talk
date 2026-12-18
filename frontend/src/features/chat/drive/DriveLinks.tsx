import { WorkspacePanel } from "../WorkspacePanel";
import { DriveAudience } from "./DriveAudience";
import { DriveAccess } from "./DriveAccess";
import { useEffect, useRef, useState } from "react";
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
  useEffect(() => {
    if (!expiresAt) return;
    const timer = window.setTimeout(
      () => setExpired(true),
      Math.max(0, expiresAt - Date.now()),
    );
    return () => window.clearTimeout(timer);
  }, [expiresAt]);
  const [once, setOnce] = useState(true);
  const [hours, setHours] = useState(24);
  const [recipient, setRecipient] = useState<string>();
  const valid =
    recipient === "" ||
    targets.some((item) => item.id === "account/" + recipient);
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
            recipient: recipient || null,
            once,
            expires,
          },
        });
        // Only this keyed editor retains the issued URL across Activity visits.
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
    <WorkspacePanel frame="wide" className="mx-auto max-w-2xl overflow-y-auto">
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
            {!expired && link && <p>{t("meshDrive.shared")}</p>}
            {link && (
              <p className="break-all" role="status">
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
              value={
                recipient === undefined
                  ? ""
                  : recipient
                    ? "account/" + recipient
                    : "bearer/*"
              }
              onChange={(id) =>
                setRecipient(id.startsWith("account/") ? id.slice(8) : "")
              }
              choices={[
                { id: "bearer/*", label: t("meshDrive.bearer") },
                ...targets.filter((x) => x.id.startsWith("account/")),
              ]}
            />
            <label>
              {t("meshDrive.duration")}{" "}
              <select
                className="rounded-md border bg-background p-2"
                value={hours}
                onChange={(e) => setHours(Number(e.target.value))}
              >
                {[1, 24, 168].map((h) => (
                  <option key={h} value={h}>
                    {h} h
                  </option>
                ))}
              </select>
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
            disabled={expired}
            value={expired ? "" : link}
            onChange={(e) => setLink(e.target.value)}
            onFocus={(e) => e.target.select()}
          />
        )}
        {error && <p role="alert">{error}</p>}
        <div className="flex flex-wrap gap-2">
          {entry && link && (
            <Button
              disabled={expired}
              onClick={async () => {
                if (Date.now() >= expiresAt) {
                  setExpired(true);
                  return;
                }
                try {
                  await navigator.clipboard.writeText(link);
                  setCopied(true);
                  fail("");
                } catch {
                  setCopied(false);
                  fail(t("lanReview.copyFailed"));
                }
              }}
            >
              {t(copied && !expired ? "lanReview.copied" : "lanReview.copy")}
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
