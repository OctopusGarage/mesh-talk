import { useLayoutEffect, useEffect, useId, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import type { RelayInfo, RelayChange } from "./translationSession";

function recipient(value: string) {
  try {
    const url = new URL(value);
    const local = ["localhost", "127.0.0.1", "[::1]"].includes(url.hostname);
    if (
      url.username ||
      url.password ||
      url.search ||
      url.hash ||
      (url.protocol !== "https:" && !(local && url.protocol === "http:"))
    )
      return "";
    return url.host;
  } catch {
    return "";
  }
}

export function RelaySettings({
  config,
  selected,
  configure,
}: {
  config?: RelayInfo | null;
  selected: boolean;
  configure: (change: RelayChange) => Promise<void>;
}) {
  const { t } = useTranslation();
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
  const [host, showHost] = useState(() => recipient(config?.endpoint ?? ""));
  const addressError = error === "endpoint";
  const keyError = error === "denied" || error === "missingKey";
  const modelError = error === "model" || error === "rejectedModel";
  useEffect(() => {
    if (selected) expand(true);
  }, [selected]);
  useEffect(() => {
    if (!error || testing || !open) return;
    const input =
      error === "endpoint" || !url.current?.value.trim()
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
    setKeyCleared(false);
    const change: RelayChange = clear
      ? { action: "remove" }
      : {
          action: "save",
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
    secret.current.value = "";
    setKeyCleared(!clear);
    test(true);
    fail("");
    try {
      await configure(change);
    } catch (e) {
      if (e === "model" && change.action === "save" && change.model) {
        fail("rejectedModel");
        return;
      }
      fail(
        typeof e === "string" &&
          [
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
        <span>{t("translation.relay")}</span>
        <span
          className="ml-auto min-w-0 max-w-[50%] truncate text-xs text-muted-foreground"
          title={config?.model}
        >
          {config ? config.model || t("translation.relayDefault") : "OpenAI"}
        </span>
      </button>
      <div
        aria-busy={testing}
        hidden={!open}
        className="min-w-0 space-y-2 text-xs"
      >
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
              showHost(recipient(event.currentTarget.value.trim()));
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
              error && !modelError && !addressError ? errorId : undefined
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
        </p>
        {keyCleared && !error && !testing && (
          <p role="status">{t("translation.reenterKey")}</p>
        )}
        {host && !removing && (
          <p
            className="font-medium [overflow-wrap:anywhere]"
            aria-live="polite"
          >
            {t("translation.relayProbe", { host })}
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
                onClick={() => void submit(false)}
              >
                {t(testing ? "common.loading" : "translation.relaySave")}
              </Button>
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
