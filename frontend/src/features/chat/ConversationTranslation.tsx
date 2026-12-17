import { useContext, type ComponentProps } from "react";
import { Languages } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import {
  TranslationContext,
  useConversationTranslation,
} from "./useConversationTranslation";
export function ConversationMain({
  scope,
  ...props
}: ComponentProps<"main"> & {
  scope: Parameters<typeof useConversationTranslation>[0];
}) {
  const translation = useConversationTranslation(scope);
  return (
    <TranslationContext.Provider value={translation}>
      <main {...props} />
    </TranslationContext.Provider>
  );
}
export function TranslationToggle() {
  const state = useContext(TranslationContext);
  const { t } = useTranslation();
  if (!state) return null;
  const label = t("translation.auto");
  return (
    <>
      <Button
        variant="ghost"
        size="icon"
        title={label}
        aria-label={label}
        aria-pressed={state.enabled}
        disabled={state.saving}
        onClick={() => void state.toggle()}
        className="aria-pressed:bg-accent aria-pressed:text-signal"
      >
        <Languages className="size-4" />
      </Button>
      {state.failed && (
        <span role="alert" className="text-xs">
          {t("translation.failed")}
        </span>
      )}
    </>
  );
}
