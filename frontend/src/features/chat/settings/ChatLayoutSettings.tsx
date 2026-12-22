import { Radio } from "@/components/ui/radio";
import { ArrowDown } from "lucide-react";
import { useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import {
  readChatLayout,
  chatTextClass,
  type ChatLayout,
} from "@/lib/chatLayout";
import { cn } from "@/lib/utils";
import type { SettingsController } from "./useSettingsController";

const groups = [
  { field: "chat_message_side", label: "side", choices: ["left", "right"] },
  {
    field: "chat_message_spacing",
    label: "spacing",
    choices: ["comfortable", "compact"],
  },
  {
    field: "chat_text_size",
    label: "size",
    choices: ["standard", "large", "larger"],
  },
] as const;

const previewMessages = [
  { sender: "previewAlex", body: "previewIncoming", mine: false },
  { sender: "previewYou", body: "previewOutgoing", mine: true },
  { sender: "previewSam", body: "previewThird", mine: false },
] as const;

type Props = Pick<SettingsController, "update"> & {
  layoutErrors?: SettingsController["layoutErrors"];
  layoutEdits?: SettingsController["layoutEdits"];
  confirmedLayout?: SettingsController["confirmedLayout"];
  latestLayout?: SettingsController["latestLayout"];
  settings: NonNullable<SettingsController["settings"]>;
};

export type LayoutEdit = {
  field: keyof ChatLayout;
  patch: Partial<ChatLayout>;
};

export function ChatLayoutSettings({
  settings,
  update,
  layoutErrors,
  layoutEdits,
  confirmedLayout,
  latestLayout,
}: Props) {
  const { t } = useTranslation();
  const jump = useRef<HTMLButtonElement>(null);
  const preview = useRef<HTMLElement>(null);
  const localSaved = useState<Record<string, LayoutEdit>>({});
  const localLatest = useRef<Record<string, LayoutEdit>>({});
  const [saved, setSaved] = confirmedLayout ?? localSaved;
  const latest = latestLayout ?? localLatest;
  const localEdits = useState<LayoutEdit[]>([]);
  const [pending, setPending] = layoutEdits ?? localEdits;
  const confirmed = readChatLayout(settings);
  const layout = pending.reduce(
    (result, edit) => ({ ...result, ...edit.patch }),
    confirmed,
  );
  const mineOnRight = layout.chat_message_side === "right";
  const choose = async <K extends keyof ChatLayout>(
    field: K,
    value: ChatLayout[K],
  ) => {
    const edit = { field, patch: { [field]: value } };
    latest.current[field] = edit;
    setSaved((previous) => {
      const next = { ...previous };
      delete next[field];
      return next;
    });
    setPending((previous) => [
      ...previous.filter((item) => item.field !== field),
      edit,
    ]);
    try {
      const accepted = await update(edit.patch, "appearance");
      if (accepted && latest.current[field] === edit)
        setSaved((previous) => ({ ...previous, [field]: edit }));
    } finally {
      setPending((previous) => previous.filter((item) => item !== edit));
    }
  };

  return (
    <section
      id="setting-chat-layout"
      tabIndex={-1}
      aria-labelledby="chat-layout-heading"
      className="@container min-w-0 [overflow-wrap:anywhere] space-y-4 rounded-xl border bg-card p-4 text-card-foreground"
    >
      <div>
        <div className="flex items-center justify-between gap-2">
          <h3
            id="chat-layout-heading"
            className="font-display text-base font-semibold leading-5 tracking-tight"
          >
            {t("settings.chatLayout.title")}
          </h3>
          <button
            type="button"
            ref={jump}
            aria-controls="chat-layout-preview"
            className="inline-flex items-center gap-1 rounded-md px-2 py-1 text-[13px] font-medium text-primary hover:bg-accent focus-visible:ring-2 focus-visible:ring-ring"
            onClick={() => {
              preview.current?.focus({ preventScroll: true });
              preview.current?.scrollIntoView({ block: "nearest" });
            }}
          >
            {t("settings.chatLayout.preview")}
            <ArrowDown aria-hidden="true" className="size-3.5" />
          </button>
        </div>
        <p className="mt-1 text-[13px] leading-5 text-muted-foreground">
          {t("settings.chatLayout.scope")}
        </p>
      </div>
      <div className="grid items-start gap-4 @min-[25rem]:grid-cols-[minmax(0,0.9fr)_minmax(0,1.1fr)]">
        <div className="min-w-0 space-y-4">
          {groups.map(({ field, label, choices }) => (
            <fieldset key={field} className="min-w-0">
              <legend className="mb-1.5 max-w-full text-sm font-medium">
                {t(`settings.chatLayout.${label}`)}
              </legend>
              <div className="inline-flex max-w-full flex-wrap gap-1 rounded-lg bg-muted p-1">
                {choices.map((value) => (
                  <label
                    key={value}
                    className="flex max-w-full cursor-pointer items-center gap-1 rounded-md px-2 py-1 has-checked:bg-background"
                  >
                    <Radio
                      className="peer size-3.5 shrink-0 cursor-pointer accent-primary focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring"
                      name={field}
                      aria-describedby={`feedback-${field}`}
                      value={value}
                      checked={layout[field] === value}
                      onChange={() => void choose(field, value)}
                    />
                    <span className="min-w-0 break-words text-[13px] font-medium text-muted-foreground peer-checked:text-foreground">
                      {t(`settings.chatLayout.${value}`)}
                    </span>
                  </label>
                ))}
              </div>
              <div id={`feedback-${field}`}>
                {layoutErrors?.[label] && (
                  <p
                    role="alert"
                    className="mt-1 text-[13px] text-destructive [overflow-wrap:anywhere]"
                  >
                    {t("settings.saveFailed", {
                      error: layoutErrors[label].detail,
                    })}
                  </p>
                )}
                {saved[field]?.patch[field] === confirmed[field] && (
                  <p
                    role="status"
                    className="mt-1 text-[13px] text-muted-foreground [overflow-wrap:anywhere]"
                  >
                    {t("settings.saved")} ·{" "}
                    {t(`settings.chatLayout.${confirmed[field]}`)}
                  </p>
                )}
                {pending.some((edit) => edit.field === field) && (
                  <p
                    role="status"
                    className="mt-1 text-[13px] text-muted-foreground [overflow-wrap:anywhere]"
                  >
                    {t("settings.layoutPending", {
                      pending: t(`settings.chatLayout.${layout[field]}`),
                      current: t(`settings.chatLayout.${confirmed[field]}`),
                    })}
                  </p>
                )}
              </div>
            </fieldset>
          ))}
        </div>
        <figure
          id="chat-layout-preview"
          ref={preview}
          tabIndex={-1}
          aria-labelledby="chat-preview-caption"
          className="min-w-0 rounded-lg border bg-background p-3 focus-visible:outline-2 focus-visible:outline-ring"
        >
          <figcaption
            id="chat-preview-caption"
            className="mb-3 text-[13px] font-medium text-muted-foreground"
          >
            {t("settings.chatLayout.preview")}
          </figcaption>
          <button
            type="button"
            className="mb-2 text-[13px] text-primary underline"
            onClick={() => jump.current?.focus()}
          >
            {t("common.back")} · {t("settings.chatLayout.title")}
          </button>
          <div
            className={cn(
              "flex flex-col leading-normal",
              layout.chat_message_spacing === "compact" ? "gap-1" : "gap-3",
              chatTextClass[layout.chat_text_size],
            )}
          >
            {previewMessages.map(({ sender, body, mine }) => {
              const onRight = mine === mineOnRight;
              return (
                <div
                  key={sender}
                  className={cn(
                    "flex max-w-[76%] flex-col gap-1",
                    onRight ? "self-end items-end" : "self-start items-start",
                  )}
                >
                  <span className="px-1 text-[13px] font-medium text-muted-foreground">
                    {t(`settings.chatLayout.${sender}`)}
                  </span>
                  <p
                    className={cn(
                      "max-w-full break-words rounded-xl px-3 py-2",
                      onRight ? "rounded-br-sm" : "rounded-bl-sm",
                      mine
                        ? "bg-bubble-own text-[hsl(var(--bubble-own-foreground))]"
                        : "border bg-muted",
                    )}
                  >
                    {t(`settings.chatLayout.${body}`)}
                  </p>
                </div>
              );
            })}
          </div>
        </figure>
      </div>
    </section>
  );
}
