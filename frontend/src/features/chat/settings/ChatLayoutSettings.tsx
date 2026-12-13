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
  settings: NonNullable<SettingsController["settings"]>;
};

type LayoutEdit = {
  field: keyof ChatLayout;
  patch: Partial<ChatLayout>;
};

export function ChatLayoutSettings({ settings, update }: Props) {
  const { t } = useTranslation();
  const preview = useRef<HTMLElement>(null);
  const [pending, setPending] = useState<LayoutEdit[]>([]);
  const layout = pending.reduce(
    (result, edit) => ({ ...result, ...edit.patch }),
    readChatLayout(settings),
  );
  const mineOnRight = layout.chat_message_side === "right";
  const choose = async <K extends keyof ChatLayout>(
    field: K,
    value: ChatLayout[K],
  ) => {
    const edit = { field, patch: { [field]: value } };
    setPending((previous) => [
      ...previous.filter((item) => item.field !== field),
      edit,
    ]);
    try {
      await update(edit.patch, "appearance");
    } finally {
      setPending((previous) => previous.filter((item) => item !== edit));
    }
  };

  return (
    <section
      id="setting-chat-layout"
      tabIndex={-1}
      aria-labelledby="chat-layout-heading"
      className="@container space-y-4 rounded-xl border bg-card p-4 text-card-foreground"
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
            aria-controls="chat-layout-preview"
            className="inline-flex items-center gap-1 rounded-md px-2 py-1 text-xs font-medium text-primary hover:bg-accent focus-visible:ring-2 focus-visible:ring-ring @min-[25rem]:hidden"
            onClick={() => {
              preview.current?.focus({ preventScroll: true });
              preview.current?.scrollIntoView({ block: "nearest" });
            }}
          >
            {t("settings.chatLayout.preview")}
            <ArrowDown aria-hidden="true" className="size-3.5" />
          </button>
        </div>
        <p className="mt-1 text-xs leading-5 text-muted-foreground">
          {t("settings.chatLayout.scope")}
        </p>
      </div>
      <div className="grid items-start gap-4 @min-[25rem]:grid-cols-[minmax(0,0.9fr)_minmax(0,1.1fr)]">
        <div className="min-w-0 space-y-4">
          {groups.map(({ field, label, choices }) => (
            <fieldset key={field} className="min-w-0">
              <legend className="mb-1.5 text-sm font-medium">
                {t(`settings.chatLayout.${label}`)}
              </legend>
              <div className="inline-flex max-w-full flex-wrap gap-1 rounded-lg bg-muted p-1">
                {choices.map((value) => (
                  <label
                    key={value}
                    className="relative max-w-full cursor-pointer"
                  >
                    <input
                      type="radio"
                      className="peer absolute inset-0 h-full w-full cursor-pointer opacity-0"
                      name={field}
                      value={value}
                      checked={layout[field] === value}
                      onChange={() => void choose(field, value)}
                    />
                    <span className="block break-words rounded-md px-3 py-1.5 text-xs font-medium text-muted-foreground peer-checked:bg-background peer-checked:text-foreground peer-checked:shadow-sm peer-focus-visible:outline-2 peer-focus-visible:outline-ring">
                      {t(`settings.chatLayout.${value}`)}
                    </span>
                  </label>
                ))}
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
            className="mb-3 text-xs font-medium text-muted-foreground"
          >
            {t("settings.chatLayout.preview")}
          </figcaption>
          <div
            className={cn(
              "flex flex-col leading-[1.55]",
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
                  <span className="px-1 text-xs font-medium text-muted-foreground">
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
