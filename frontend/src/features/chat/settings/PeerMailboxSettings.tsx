import { useState } from "react";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { AppSelect } from "@/components/ui/app-select";
import { Inbox, Mail, X } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Switch } from "@/components/ui/switch";
import type { AppSettings } from "@/lib/types";
import { useChat } from "@/store/chat";
import { SettingsRow, SettingsSection, SELECT_CLASS } from "./primitives";
import type { SettingsController } from "./useSettingsController";

type Policy = NonNullable<AppSettings["peer_mailbox"]>;
const defaults: Policy = {
  send: false,
  receive: false,
  host: false,
  helper: "",
  clients: [],
  correspondents: [],
};

export function PeerMailboxSettings({
  controller: c,
  host = false,
}: {
  controller: SettingsController;
  host?: boolean;
}) {
  const { t } = useTranslation();
  const peers = useChat((s) => s.peers);
  const [review, setReview] = useState(false);
  if (!c.settings) return null;
  const p = c.settings.peer_mailbox ?? defaults;
  const disabled =
    c.saving || (host && c.settings.assistance?.enabled === false);
  const update = (change: Partial<Policy>) =>
    void c.update(
      { peer_mailbox: { ...p, ...change } },
      host ? "assistance" : "delivery",
    );
  const choices = peers.filter(
    (peer) =>
      !peer.post_office &&
      peer.online !== false &&
      peer.discovered_on_lan &&
      /^[a-f0-9]{32}$/.test(peer.user_id),
  );
  function label(id: string) {
    const name = peers.find((peer) => peer.user_id === id)?.name;
    return name ? name + " · " + id.slice(0, 8) + "…" + id.slice(-4) : id;
  }
  const list = host ? "clients" : "correspondents";
  const selected = p[list];
  const switches = host ? (["host"] as const) : (["send", "receive"] as const);
  const active = host ? p.host : p.send || p.receive;
  return (
    <SettingsSection
      title={t(host ? "settings.mailbox.volunteer" : "settings.mailbox.title")}
    >
      {switches.map((key, index) => {
        const id = "setting-mailbox-" + key;
        return (
          <SettingsRow
            key={key}
            id={id}
            reason={
              host && c.settings?.assistance?.enabled === false
                ? t("settings.assistanceRequired")
                : undefined
            }
            title={t("settings.mailbox." + key)}
            icon={<Mail className="size-4" />}
            desc={
              index === 0
                ? t(
                    host
                      ? "settings.mailbox.hostHelp"
                      : "settings.mailbox.help",
                  )
                : null
            }
            control={
              <Switch
                id={id}
                disabled={disabled}
                checked={p[key]}
                onCheckedChange={(value) =>
                  key === "host" && !value
                    ? setReview(true)
                    : update({ [key]: value })
                }
              />
            }
          />
        );
      })}
      {host && p.host && review && (
        <Dialog open onOpenChange={setReview}>
          <DialogContent
            onCloseAutoFocus={(event) => {
              event.preventDefault();
              document.getElementById("setting-mailbox-host")?.focus();
            }}
          >
            <DialogHeader>
              <DialogTitle>{t("settings.stopHosting")}</DialogTitle>
              <DialogDescription>
                {t("settings.mailbox.hostHelp")}
              </DialogDescription>
            </DialogHeader>
            <div className="flex flex-wrap justify-end gap-2">
              <Button
                autoFocus
                variant="outline"
                onClick={() => setReview(false)}
              >
                {t("common.cancel")}
              </Button>
              <Button
                variant="destructive"
                disabled={disabled}
                onClick={() => {
                  setReview(false);
                  update({ host: false });
                }}
              >
                {t("settings.stopHosting")}
              </Button>
            </div>
          </DialogContent>
        </Dialog>
      )}
      {active &&
        !host &&
        p.helper &&
        !choices.some((peer) => peer.user_id === p.helper) && (
          <p role="status" className="px-4 py-2 text-xs text-muted-foreground">
            {t("settings.mailbox.unavailable")}
          </p>
        )}
      {active && (
        <>
          {!host && (
            <SettingsRow
              id="setting-mailbox-helper"
              icon={<Inbox className="size-4" />}
              title={t("settings.mailbox.helper")}
              desc={null}
              control={
                <AppSelect
                  id="setting-mailbox-helper"
                  className={SELECT_CLASS + " max-w-48"}
                  disabled={disabled}
                  title={p.helper}
                  value={p.helper}
                  onChange={(e) => update({ helper: e.target.value })}
                >
                  <option value="">{t("settings.mailbox.choose")}</option>
                  {p.helper &&
                    !choices.some((peer) => peer.user_id === p.helper) && (
                      <option disabled value={p.helper}>
                        {label(p.helper)}
                      </option>
                    )}
                  {choices
                    .filter((peer) => !selected.includes(peer.user_id))
                    .map((peer) => (
                      <option
                        title={peer.user_id}
                        value={peer.user_id}
                        key={peer.user_id}
                      >
                        {label(peer.user_id)}
                      </option>
                    ))}
                </AppSelect>
              }
            />
          )}
          <SettingsRow
            id={"setting-mailbox-" + list}
            icon={<Inbox className="size-4" />}
            title={t("settings.mailbox." + list)}
            desc={t("settings.mailbox.limit")}
            control={
              <AppSelect
                id={"setting-mailbox-" + list}
                className={SELECT_CLASS + " max-w-48"}
                disabled={disabled || selected.length >= 16}
                value=""
                onChange={(e) => {
                  if (e.target.value)
                    update({ [list]: [...selected, e.target.value] });
                }}
              >
                <option value="">{t("settings.mailbox.add")}</option>
                {choices
                  .filter(
                    (peer) =>
                      !selected.includes(peer.user_id) &&
                      (host || peer.user_id !== p.helper),
                  )
                  .map((peer) => (
                    <option
                      title={peer.user_id}
                      value={peer.user_id}
                      key={peer.user_id}
                    >
                      {label(peer.user_id)}
                    </option>
                  ))}
              </AppSelect>
            }
          />
          {selected.length > 0 && (
            <div className="flex flex-wrap gap-2 px-4 pb-3">
              {selected.map((id) => (
                <button
                  key={id}
                  type="button"
                  disabled={c.saving}
                  title={id}
                  aria-label={t("settings.mailbox.remove", {
                    device: label(id),
                  })}
                  className="inline-flex max-w-full items-center gap-2 rounded-full bg-muted px-3 py-1 text-xs hover:bg-accent"
                  onClick={() =>
                    update({ [list]: selected.filter((item) => item !== id) })
                  }
                >
                  <span className="truncate">{label(id)}</span>
                  <X className="size-3 shrink-0" />
                </button>
              ))}
            </div>
          )}
        </>
      )}
    </SettingsSection>
  );
}
