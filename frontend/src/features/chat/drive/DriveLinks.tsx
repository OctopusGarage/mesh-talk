import { DriveAudience } from "./DriveAudience";
import { useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { save } from "@tauri-apps/plugin-dialog";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import {
  DialogContent,
  DialogHeader,
  DialogTitle,
  DialogDescription,
} from "@/components/ui/dialog";
import { errorMessage } from "@/lib/error";

interface Props {
  owner: string;
  entry?: { id: string; revision: number; name: string };
  targets: { id: string; label: string }[];
  close: (outcome: "cancel" | "created" | "saved") => void;
}
export function DriveLinks({ owner, entry, targets, close }: Props) {
  const { t } = useTranslation();
  const [link, setLink] = useState("");
  const [once, setOnce] = useState(true);
  const [hours, setHours] = useState(24);
  const [recipient, setRecipient] = useState("");
  const [copied, setCopied] = useState(false);
  const [busy, working] = useState(false);
  const [error, fail] = useState("");
  const mounted = useRef(false);
  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
    };
  }, []);
  async function submit() {
    working(true);
    fail("");
    try {
      if (entry) {
        const result = await invoke<{ link: string }>("owner_drive", {
          owner,
          action: {
            op: "createLink",
            id: entry.id,
            revision: entry.revision,
            recipient: recipient || null,
            once,
            expires: Date.now() + hours * 3600000,
          },
        });
        if (mounted.current) setLink(result.link);
      } else {
        const path = await save({});
        if (!path || !mounted.current) return;
        await invoke("owner_drive_remote", {
          owner,
          source: "",
          device: "",
          action: { op: "openLink", link: link.trim(), path },
        });
        if (mounted.current) close("saved");
      }
    } catch (e) {
      fail(errorMessage(e));
    } finally {
      working(false);
    }
  }
  return (
    <DialogContent className="max-h-[90dvh] overflow-y-auto">
      <DialogHeader>
        <DialogTitle>
          {t(entry ? "meshDrive.createLink" : "meshDrive.openLink")}
        </DialogTitle>
        <DialogDescription>{t("meshDrive.linkInfo")}</DialogDescription>
      </DialogHeader>
      <fieldset disabled={busy} className="grid min-w-0 gap-3 text-sm">
        {entry && <strong className="truncate">{entry.name}</strong>}
        {entry && !link ? (
          <>
            <DriveAudience
              value={recipient ? "account/" + recipient : "bearer/*"}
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
            aria-label={t("meshDrive.createLink")}
            placeholder="meshdrive://…"
            autoComplete="off"
            spellCheck={false}
            readOnly={!!entry}
            value={link}
            onChange={(e) => setLink(e.target.value)}
            onFocus={(e) => e.target.select()}
          />
        )}
        {error && <p role="alert">{error}</p>}
        <div className="flex flex-wrap gap-2">
          {entry && link && (
            <Button
              onClick={async () => {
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
              {t(copied ? "lanReview.copied" : "lanReview.copy")}
            </Button>
          )}
          {(!entry || !link) && (
            <Button
              disabled={!entry && !link.trim()}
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
    </DialogContent>
  );
}
