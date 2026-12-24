import { useLayoutEffect, useEffect, useId, useRef, useState } from "react";
import { TriangleAlert } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import {
  isLoopbackEndpoint,
  type RelayInfo,
  type RelayChange,
  type Profiles,
  type RelaySlot,
  profile,
  relaySlots,
  profileLabel,
} from "./translationSession";

export function TranslationPrivacyNotice({
  children,
  id,
}: {
  children?: React.ReactNode;
  id?: string;
}) {
  const { t } = useTranslation();
  return (
    <div
      id={id}
      role="note"
      className="my-2 flex min-w-0 items-start gap-2 rounded-md border border-amber-500/60 bg-amber-50 p-2.5 text-left text-xs leading-relaxed text-amber-950 dark:bg-amber-950/50 dark:text-amber-100"
    >
      <TriangleAlert
        aria-hidden="true"
        className="mt-0.5 size-4 shrink-0 text-amber-700 dark:text-amber-300"
      />
      <div className="min-w-0 space-y-1 [overflow-wrap:anywhere]">
        <strong className="block text-sm">
          {t("translation.privacyTitle")}
        </strong>
        {children && <p>{children}</p>}
        <p className="font-medium">{t("translation.privacyAdvice")}</p>
      </div>
    </div>
  );
}

function recipient(value: string): URL | undefined {
  try {
    const url = new URL(value);
    const local = isLoopbackEndpoint(url);
    if (
      url.username ||
      url.password ||
      url.search ||
      url.hash ||
      (url.protocol !== "https:" && !(local && url.protocol === "http:"))
    )
      return;
    return url;
  } catch {
    return;
  }
}

export function RelayProfiles({
  source,
  selected,
  configure,
}: {
  source: Profiles;
  selected?: RelaySlot;
  configure: (change: RelayChange, slot: RelaySlot) => Promise<void>;
}) {
  const { t } = useTranslation();
  const [adding, add] = useState<RelaySlot>();
  const saved = relaySlots.filter((slot) => profile(source, slot));
  const next = relaySlots.find((slot) => !profile(source, slot));
  const draft =
    selected && !profile(source, selected)
      ? selected
      : adding && !profile(source, adding)
        ? adding
        : !saved.length
          ? next
          : undefined;
  return (
    <div className="min-w-0 border-y py-1">
      {!!saved.length && (
        <div className="flex items-center justify-between gap-2 py-1 text-xs text-muted-foreground">
          <span>
            {t("translation.relay")} · {saved.length}/{relaySlots.length}
          </span>
          {next && !draft && (
            <Button
              type="button"
              size="sm"
              variant="outline"
              onClick={() => add(next)}
            >
              + {t("translation.addProfile")}
            </Button>
          )}
        </div>
      )}
      {relaySlots.map((slot) => {
        const config = profile(source, slot);
        if (!config && slot !== draft) return null;
        return (
          <RelaySettings
            key={slot + ":" + (config?.revision ?? "new")}
            config={config}
            label={profileLabel(source, slot, t)}
            selected={selected === slot || (adding === slot && !config)}
            cancel={
              !config && saved.length && slot !== selected
                ? () => add(undefined)
                : undefined
            }
            configure={async (change) => {
              await configure(change, slot);
              if (adding === slot) add(undefined);
            }}
          />
        );
      })}
    </div>
  );
}
function RelaySettings({
  label,
  cancel,
  config,
  selected,
  configure,
}: {
  label: string;
  cancel?: () => void;
  config?: RelayInfo | null;
  selected: boolean;
  configure: (change: RelayChange) => Promise<void>;
}) {
  const { t } = useTranslation();
  const name = useRef<HTMLInputElement>(null);
  const url = useRef<HTMLInputElement>(null);
  const model = useRef<HTMLInputElement>(null);
  const secret = useRef<HTMLInputElement>(null);
  const [open, expand] = useState(selected);
  const [keyCleared, setKeyCleared] = useState(false);
  const [error, fail] = useState("");
  const [testing, test] = useState(false);
  const [removing, remove] = useState(false);
  const cancelButton = useRef<HTMLButtonElement>(null);
  const removeButton = useRef<HTMLButtonElement>(null);
  const newProfile = Boolean(cancel);
  useLayoutEffect(() => {
    if (newProfile) name.current?.focus();
  }, [newProfile]);
  const failedRemoval = useRef(false);
  const restoreRemove = useRef(false);
  const cancelRemoval = () => {
    restoreRemove.current = true;
    remove(false);
  };
  useLayoutEffect(() => {
    if (removing) cancelButton.current?.focus();
    else if (restoreRemove.current) {
      restoreRemove.current = false;
      removeButton.current?.focus();
    }
  }, [removing]);
  const errorId = useId();
  const warningId = useId();
  const [destination, showDestination] = useState(() =>
    recipient(config?.endpoint ?? ""),
  );
  const addressError = error === "endpoint";
  const keyError = error === "denied" || error === "missingKey";
  const modelError = error === "model" || error === "rejectedModel";
  useEffect(() => {
    if (selected) expand(true);
  }, [selected]);
  useEffect(() => {
    if (!error || testing || !open) return;
    const input = failedRemoval.current
      ? removeButton.current
      : error === "name"
        ? name.current
        : error === "endpoint" || !url.current?.value.trim()
          ? url.current
          : modelError
            ? model.current
            : secret.current;
    if (
      document.activeElement === document.body ||
      secret.current?.closest("[role=dialog]") === document.activeElement ||
      secret.current?.closest("fieldset")?.contains(document.activeElement)
    )
      input?.focus();
  }, [error, testing, open, modelError]);
  async function submit(clear: boolean) {
    if (testing || !secret.current) return;
    failedRemoval.current = false;
    setKeyCleared(false);
    const change: RelayChange = clear
      ? { action: "remove" }
      : {
          action: "save",
          name: name.current!.value.trim(),
          endpoint: url.current!.value.trim(),
          model: model.current!.value.trim(),
          key: secret.current.value.trim(),
        };
    if (
      change.action === "save" &&
      (!recipient(change.endpoint) || !change.key)
    ) {
      fail(!recipient(change.endpoint) ? "endpoint" : "missingKey");
      return;
    }
    if (!clear) {
      secret.current.value = "";
      setKeyCleared(true);
    }
    test(true);
    fail("");
    try {
      await configure(change);
      if (clear && secret.current) secret.current.value = "";
    } catch (e) {
      failedRemoval.current = clear;
      if (e === "model" && change.action === "save" && change.model) {
        fail("rejectedModel");
        return;
      }
      fail(
        typeof e === "string" &&
          [
            "name",
            "invalid",
            "denied",
            "credential",
            "limited",
            "model",
            "endpoint",
            "storage",
            "session",
            "echo",
          ].includes(e)
          ? e
          : "network",
      );
    } finally {
      test(false);
      remove(false);
    }
  }
  return (
    <div className="min-w-0 space-y-2 py-1">
      <button
        type="button"
        className="flex w-full items-center gap-2 text-left text-sm"
        disabled={testing}
        aria-expanded={open}
        onClick={() => {
          expand(!open);
          remove(false);
        }}
      >
        <span aria-hidden="true">{open ? "▾" : "▸"}</span>
        <span className="min-w-0 [overflow-wrap:anywhere]">{label}</span>
        <span
          className="ml-auto min-w-0 max-w-[50%] truncate text-xs text-muted-foreground"
          title={config?.model}
        >
          {config
            ? config.model || t("translation.relayDefault")
            : t("translation.compatible")}
        </span>
      </button>
      <div
        aria-busy={testing}
        hidden={!open}
        className="min-w-0 space-y-2 text-xs"
      >
        <label className="block">
          {t("translation.profileName")}
          <Input
            ref={name}
            disabled={testing}
            maxLength={32}
            autoComplete="off"
            placeholder={label}
            defaultValue={config?.name}
            aria-invalid={error === "name"}
            aria-describedby={error === "name" ? errorId : undefined}
            onChange={() => {
              if (error === "name") fail("");
            }}
          />
        </label>
        <label className="block">
          API URL
          <Input
            disabled={testing}
            ref={url}
            aria-invalid={addressError}
            aria-describedby={addressError ? errorId : undefined}
            type="url"
            autoComplete="off"
            spellCheck={false}
            maxLength={1024}
            defaultValue={config?.endpoint}
            placeholder="https://api.openai.com/v1"
            onChange={(event) => {
              showDestination(recipient(event.currentTarget.value.trim()));
              fail("");
              if (secret.current?.value) {
                secret.current.value = "";
                setKeyCleared(true);
              }
            }}
          />
        </label>
        <label className="block">
          {t("translation.model")}
          <Input
            disabled={testing}
            ref={model}
            autoComplete="off"
            spellCheck={false}
            maxLength={200}
            defaultValue={config?.model}
            placeholder={t("translation.relayDefault")}
            onChange={() => {
              if (modelError) fail("");
            }}
            aria-invalid={modelError}
            aria-describedby={modelError ? errorId : undefined}
          />
        </label>
        <label className="block">
          API Key
          <Input
            disabled={testing}
            ref={secret}
            onChange={() => {
              setKeyCleared(false);
              if (keyError || error === "invalid") fail("");
            }}
            aria-invalid={keyError}
            aria-describedby={
              error && error !== "name" && !modelError && !addressError
                ? errorId
                : undefined
            }
            type="password"
            autoComplete="new-password"
            spellCheck={false}
            maxLength={1024}
            placeholder={config ? "••••••••" : "sk-…"}
          />
        </label>
        <p className="text-muted-foreground">
          {t("translation.relayTestInfo")}
          {config && " " + t("translation.relayReplaceInfo")}
        </p>
        {keyCleared && !error && !testing && (
          <p role="status">{t("translation.reenterKey")}</p>
        )}
        {destination && !removing && !isLoopbackEndpoint(destination) && (
          <TranslationPrivacyNotice id={warningId}>
            {t("translation.privacyContext")}
          </TranslationPrivacyNotice>
        )}
        {destination && !removing && (
          <p
            className="font-medium [overflow-wrap:anywhere]"
            aria-live="polite"
          >
            {t("translation.relayProbe", { host: destination.host })}
          </p>
        )}
        {error && (
          <p id={errorId} role="alert" className="text-destructive">
            {t("translation.relayError_" + error)}
            {keyCleared &&
              error !== "missingKey" &&
              " " + t("translation.reenterKey")}
          </p>
        )}
        <div
          className="flex flex-wrap items-center gap-2"
          data-confirming-removal={removing ? "" : undefined}
          onKeyDown={(event) => {
            if (removing && event.key === "Escape") {
              event.stopPropagation();
              event.preventDefault();
              cancelRemoval();
            }
          }}
        >
          {removing ? (
            <>
              <Button
                disabled={testing}
                type="button"
                variant="ghost"
                size="sm"
                ref={cancelButton}
                onClick={cancelRemoval}
              >
                {t("common.cancel")}
              </Button>
              <Button
                disabled={testing}
                type="button"
                variant="destructive"
                size="sm"
                onClick={() => void submit(true)}
              >
                {t("common.remove")}
              </Button>
            </>
          ) : (
            <>
              <Button
                disabled={testing}
                type="button"
                className="h-auto min-h-8 max-w-full py-1.5 whitespace-normal"
                size="sm"
                aria-describedby={
                  destination && !isLoopbackEndpoint(destination)
                    ? warningId
                    : undefined
                }
                onClick={() => void submit(false)}
              >
                {t(testing ? "common.loading" : "translation.relaySave")}
              </Button>
              {cancel && (
                <Button
                  type="button"
                  size="sm"
                  variant="outline"
                  onClick={cancel}
                  disabled={testing}
                >
                  {t("common.cancel")}
                </Button>
              )}
              {config && (
                <Button
                  disabled={testing}
                  variant="ghost"
                  size="sm"
                  type="button"
                  ref={removeButton}
                  onClick={() => remove(true)}
                >
                  {t("common.remove")}
                </Button>
              )}
            </>
          )}
        </div>
      </div>
    </div>
  );
}
