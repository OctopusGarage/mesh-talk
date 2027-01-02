import { useEffectEvent, useLayoutEffect, useRef, useState } from "react";
import { ScanQrCode } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { pairingCode, pairingPixels } from "@/lib/linkedDevices/pairingCode";

/** The caller owns the selected source and consent. An image can only fill the field. */
export function PairingCodeInput({
  id,
  value,
  disabled,
  onChange,
  feedback,
}: {
  id: string;
  value: string;
  disabled: boolean;
  onChange: (code: string) => void;
  feedback?: string;
}) {
  const { t } = useTranslation();
  const picker = useRef<HTMLInputElement>(null);
  const choose = useRef<HTMLButtonElement>(null);
  const field = useRef<HTMLInputElement>(null);
  const [image, setImage] = useState<{ file: File; previous: string }>();
  const [failure, setFailure] = useState<
    "invalidQr" | "multipleQr" | "qrTimeout" | "qrInterrupted"
  >();
  const [blurred, setBlurred] = useState(false);
  const compact = value.replace(/\s+/g, "");
  const invalid =
    !!compact &&
    (!/^[a-f0-9]{1,32}$/i.test(compact) ||
      ((blurred || !!failure) && compact.length !== 32));

  const scanned = useEffectEvent((code: string | null, timedOut = false) => {
    setImage(undefined);
    setFailure(
      document.hidden
        ? "qrInterrupted"
        : code
          ? undefined
          : timedOut
            ? "qrTimeout"
            : "invalidQr",
    );
    onChange(code ?? image?.previous ?? "");
    if (
      !document.hidden &&
      (document.activeElement === document.body ||
        document.activeElement === choose.current ||
        document.activeElement === picker.current)
    )
      field.current?.focus();
  });

  // Submitting a retained entry supersedes any previous image feedback.
  useLayoutEffect(() => {
    if (disabled) setFailure(undefined);
  }, [disabled]);

  // Mounted for one visible source only. Retire the worker, deadline and
  // visibility listener together, even if bitmap creation settles late.
  useLayoutEffect(() => {
    if (!image) return;
    if (disabled) {
      setImage(undefined);
      return;
    }
    if (document.hidden) return scanned(null);
    const owner = new AbortController();
    const { signal } = owner;
    let worker: Worker | undefined;
    const stop = () => {
      if (signal.aborted) return;
      owner.abort();
      worker?.terminate();
      clearTimeout(timer);
    };
    const finish = (code: string | null, timedOut = false) => {
      if (signal.aborted) return;
      stop();
      scanned(document.hidden ? null : code, timedOut);
    };
    const timer = window.setTimeout(() => finish(null, true), 5000);
    document.addEventListener(
      "visibilitychange",
      () => {
        if (document.hidden) finish(null);
      },
      { signal },
    );
    void pairingPixels(image.file, signal)
      .then((frame) => {
        if (signal.aborted) return;
        if (!frame) return finish(null);
        worker = new Worker(
          new URL("../chat/imageQr.worker.ts", import.meta.url),
          { type: "module" },
        );
        worker.onmessage = ({ data }: MessageEvent<string | null>) =>
          finish(data ? pairingCode(data) : null);
        worker.onerror = () => finish(null);
        const { data: pixels, width, height } = frame;
        worker.postMessage({ pixels, width, height }, [pixels.buffer]);
      })
      .catch(() => finish(null));
    return stop;
  }, [image, disabled]);

  const read = (files: FileList | null) => {
    if (!files?.length || disabled || image || document.hidden) return;
    // Keep the edit visible while the parent has no submittable code.
    // Either outcome requires a new confirmation, even for the same value.
    onChange(files.length === 1 ? "" : value);
    setFailure(files.length === 1 ? undefined : "multipleQr");
    if (files.length === 1) setImage({ file: files[0], previous: value });
  };
  return (
    <div
      className="min-w-0 space-y-1.5"
      onPaste={(event) => {
        if (!event.clipboardData.files.length) return;
        event.preventDefault();
        read(event.clipboardData.files);
      }}
    >
      <div className="flex flex-wrap items-center justify-between gap-x-2">
        <label htmlFor={id} className="text-sm font-medium">
          {t("linkDevice.pairingCode")}
        </label>
        <input
          hidden
          ref={picker}
          type="file"
          accept="image/png,image/jpeg"
          disabled={disabled || !!image}
          onChange={(event) => {
            read(event.target.files);
            event.target.value = "";
          }}
        />
        <Button
          ref={choose}
          variant="ghost"
          size="sm"
          disabled={disabled || !!image}
          className="h-auto min-h-8 whitespace-normal text-primary"
          onClick={() => picker.current?.click()}
        >
          <ScanQrCode aria-hidden="true" />
          {t("linkDevice.chooseQr")}
        </Button>
      </div>
      <Input
        id={id}
        ref={field}
        dir="ltr"
        value={image?.previous ?? value}
        disabled={disabled}
        readOnly={!!image}
        autoComplete="off"
        autoCapitalize="none"
        spellCheck={false}
        placeholder="0000 0000 0000 0000 …"
        maxLength={96}
        className="h-10 px-2 font-mono text-xs"
        onBlur={() => setBlurred(true)}
        onChange={(event) => {
          setFailure(undefined);
          setBlurred(false);
          onChange(pairingCode(event.target.value) ?? event.target.value);
        }}
        aria-invalid={invalid || undefined}
        aria-describedby={[`${id}-hint`, feedback].filter(Boolean).join(" ")}
      />
      <div
        id={`${id}-hint`}
        className="flex items-start justify-between gap-2 text-xs leading-relaxed text-muted-foreground"
      >
        {image ? (
          <span role="status">{t("files.qrScanning")}</span>
        ) : failure || invalid ? (
          <span
            role={failure === "qrInterrupted" && !invalid ? "status" : "alert"}
            className={
              failure === "qrInterrupted" && !invalid
                ? undefined
                : "text-destructive"
            }
          >
            {failure && <>{t(`linkDevice.${failure}`)} </>}
            {failure && value && <>{t("deviceEnrollment.editKept")} </>}
            {invalid && <>{t("deviceEnrollment.codeFormat")} </>}
            {t("deviceEnrollment.checkId")}
          </span>
        ) : (
          <span role={pairingCode(value) ? "status" : undefined}>
            {t(
              pairingCode(value)
                ? "deviceEnrollment.checkId"
                : "linkDevice.codeHint",
            )}
          </span>
        )}
        {!!compact && (
          <span className="shrink-0 font-mono tabular-nums">
            {compact.length}/32
          </span>
        )}
      </div>
    </div>
  );
}
