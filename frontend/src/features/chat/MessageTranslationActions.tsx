import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { Languages } from "lucide-react";
import { Close as ClosePopover } from "@radix-ui/react-popover";
import {
  Popover,
  PopoverContent,
  PopoverTrigger,
} from "@/components/ui/popover";
import { cn } from "@/lib/utils";
import { profile, profileLabel } from "./translationSession";
import { languageName } from "./translationQueue";
import type {
  useComparison,
  useMessageTranslation,
} from "./useConversationTranslation";

function translationHost(endpoint?: string) {
  try {
    return endpoint ? new URL(endpoint).host : "";
  } catch {
    return "";
  }
}

function TranslationAction({
  className,
  ...props
}: React.ComponentProps<"button">) {
  return (
    <ClosePopover
      type="button"
      className={cn(
        "flex w-full rounded-md px-2.5 py-2 text-left text-[13px] hover:bg-accent focus-visible:bg-accent focus-visible:outline-none disabled:opacity-40",
        className,
      )}
      {...props}
    />
  );
}

export function MessageTranslationActions({
  translation,
  comparison,
  isChannel,
  copyText,
}: {
  translation: ReturnType<typeof useMessageTranslation>;
  comparison: ReturnType<typeof useComparison>;
  isChannel: boolean;
  copyText: (text: string) => Promise<void>;
}) {
  const { t, i18n } = useTranslation();
  const [open, setOpen] = useState(false);
  const translated = translation.result;
  const speaking = useRef<SpeechSynthesisUtterance | null>(null);
  useEffect(
    () => () => {
      if (speaking.current) {
        window.speechSynthesis?.cancel();
        speaking.current = null;
      }
    },
    [translated],
  );
  const speak = () => {
    if (!translated?.text) return;
    const synth = window.speechSynthesis;
    const voices = synth
      ?.getVoices()
      .filter((v) => v.localService && v.lang.startsWith("en"));
    const voice =
      voices?.find((v) => v.lang === translation.target) ?? voices?.[0];
    if (!voice) return;
    synth.cancel();
    const utterance = new SpeechSynthesisUtterance(translated.text);
    utterance.voice = voice;
    utterance.lang = voice.lang;
    speaking.current = utterance;
    utterance.onend = utterance.onerror = () => {
      if (speaking.current === utterance) speaking.current = null;
    };
    synth.speak(utterance);
  };

  return (
    <Popover open={open} onOpenChange={setOpen}>
      <PopoverTrigger asChild>
        <button
          type="button"
          data-testid="message-translation"
          title={t("translation.title")}
          aria-label={t("translation.title")}
          className="inline-flex size-8 items-center justify-center rounded-md text-muted-foreground hover:bg-accent hover:text-accent-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring [@media(hover:none)]:size-11"
        >
          <Languages className="size-3.5" />
        </button>
      </PopoverTrigger>
      {open && (
        <PopoverContent
          data-testid="message-translation-actions"
          aria-label={t("translation.title")}
          className="w-max max-w-[min(22rem,calc(100vw-1rem))] [overflow-wrap:anywhere]"
        >
          {comparison.available && (
            <TranslationAction onClick={comparison.open}>
              {t("translation.compare")}
            </TranslationAction>
          )}
          {comparison.active && (
            <TranslationAction
              onClick={() => {
                comparison.close();
                translation.request(false);
              }}
            >
              {t("translation.hide")}
            </TranslationAction>
          )}
          {translation.withHistory &&
            translation.relaySlot &&
            translation.source && (
              <TranslationAction
                onClick={translation.withHistory}
                className="flex-col items-start"
              >
                <span className="break-all text-xs">
                  {profileLabel(translation.source, translation.relaySlot, t)} ·{" "}
                  {translationHost(
                    profile(translation.source, translation.relaySlot)
                      ?.endpoint ?? "",
                  )}
                </span>
                {t(
                  isChannel
                    ? "translation.groupHistoryOnce"
                    : "translation.historyOnce",
                )}
              </TranslationAction>
            )}
          {!comparison.active && (
            <>
              {translated?.text && (
                <TranslationAction
                  onClick={() => void copyText(translated.text)}
                >
                  {t("translation.copy")}
                </TranslationAction>
              )}
              {translated?.text &&
                translation.target?.startsWith("en") &&
                window.speechSynthesis
                  ?.getVoices()
                  .some((v) => v.localService && v.lang.startsWith("en")) && (
                  <TranslationAction onClick={speak}>
                    {t("translation.listen")}
                  </TranslationAction>
                )}
              {translated &&
                (translated.status !== 1 ||
                  translation.manual ||
                  !!translation.historyWindow) && (
                  <TranslationAction onClick={() => translation.request(false)}>
                    {t("translation.hide")}
                  </TranslationAction>
                )}
              {translated?.status === 4 && (
                <TranslationAction disabled>
                  {t("translation.unsupported")}
                </TranslationAction>
              )}
              {!translated?.text &&
                translated?.status !== 5 &&
                translated?.status !== 4 &&
                (!translation.manual || translated) && (
                  <TranslationAction onClick={() => translation.request(true)}>
                    {translation.online &&
                      (translation.relaySlot && translation.source
                        ? profileLabel(
                            translation.source,
                            translation.relaySlot,
                            t,
                          ) + " · "
                        : "Google · ")}
                    {translated?.status === 2
                      ? t("translation.download")
                      : translated && translated.status > 1
                        ? t(
                            translation.oneTimeHistory
                              ? "translation.retryWithoutHistory"
                              : "translation.retry",
                          )
                        : t("translation.translate", {
                            language: languageName(
                              translation.target ?? "en",
                              i18n.language,
                            ),
                          })}
                  </TranslationAction>
                )}
            </>
          )}
        </PopoverContent>
      )}
    </Popover>
  );
}
