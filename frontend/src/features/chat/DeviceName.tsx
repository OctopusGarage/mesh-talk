import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { Monitor, Pencil } from "lucide-react";
import { Button } from "@/components/ui/button";
import { deviceSettings, type DeviceLabel } from "@/lib/api/deviceSettings";

export function DeviceName({
  owner,
  device,
  compact = false,
  saved,
}: {
  owner: string;
  device: string;
  compact?: boolean;
  saved?: (name: string) => void;
}) {
  const { t } = useTranslation();
  const [value, set] = useState<DeviceLabel>();
  const [draft, edit] = useState<DeviceLabel>();
  const trigger = useRef<HTMLButtonElement>(null);
  const input = useRef<HTMLInputElement>(null);
  const editing = !!draft;
  const wasEditing = useRef(false);
  useLayoutEffect(() => {
    if (editing) input.current?.focus();
    else if (wasEditing.current) trigger.current?.focus();
    wasEditing.current = editing;
  }, [editing]);
  const [busy, work] = useState(false);
  const [failed, fail] = useState(false);
  const [attempt, retry] = useState(0);
  useEffect(() => {
    let active = true;
    void deviceSettings(owner, device)
      .label()
      .then((label) => {
        if (active) set(label);
      })
      .catch(() => {
        if (active) fail(true);
      });
    return () => {
      active = false;
    };
  }, [owner, device, attempt]);
  async function save() {
    if (!draft || busy) return;
    work(true);
    fail(false);
    try {
      const next = await deviceSettings(owner, device).rename({
        ...draft,
        label: draft.label.trim(),
      });
      set(next);
      edit(undefined);
      saved?.(next.label);
    } catch {
      fail(true);
    } finally {
      work(false);
    }
  }
  return (
    <section
      className={compact ? "mt-1 text-xs" : "rounded-lg border p-3 text-sm"}
      data-testid="device-name"
    >
      {!draft ? (
        <button
          type="button"
          ref={trigger}
          disabled={!value}
          className="flex w-full items-center gap-2 text-left hover:text-signal"
          onClick={() => edit(value)}
        >
          <Monitor className="size-4 shrink-0" />
          <span className="min-w-0 flex-1">
            {t("deviceSettings.label")}
            {!compact && value?.label && (
              <bdi className="block truncate font-medium">{value.label}</bdi>
            )}
          </span>
          <Pencil className="size-3.5" />
        </button>
      ) : (
        <fieldset disabled={busy} className="space-y-2">
          <label className="block font-medium">
            {t("deviceSettings.label")}
            <input
              className="mt-1 w-full rounded-md border bg-background px-2 py-1.5"
              ref={input}
              maxLength={32}
              value={draft.label}
              onChange={(e) => edit({ ...draft, label: e.target.value })}
            />
          </label>
          <p className="text-xs text-muted-foreground">
            {t("deviceSettings.hint")}
          </p>
          <label className="flex items-start gap-2">
            <input
              className="mt-1 accent-signal"
              type="checkbox"
              checked={draft.shareLabel}
              onChange={(e) => edit({ ...draft, shareLabel: e.target.checked })}
            />
            {t("deviceSettings.share")}
          </label>
          <div className="flex justify-end gap-2">
            <Button
              type="button"
              variant="ghost"
              size="sm"
              onClick={() => {
                edit(undefined);
                fail(false);
              }}
            >
              {t("common.cancel")}
            </Button>
            <Button type="button" size="sm" onClick={() => void save()}>
              {t("common.save")}
            </Button>
          </div>
        </fieldset>
      )}
      {failed && (
        <p role="alert" className="text-xs text-destructive">
          {t("deviceSettings.error")}
          {!value && (
            <button
              type="button"
              onClick={() => {
                fail(false);
                retry((n) => n + 1);
              }}
            >
              {t("common.retry")}
            </button>
          )}
        </p>
      )}
    </section>
  );
}
