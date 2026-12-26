import { useState } from "react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { copySensitiveText } from "@/lib/sensitiveClipboard";
import { useVisitClipboard } from "@/store/linkedControl";

export function LinkedClipboard() {
  const { t } = useTranslation();
  const { send, offer } = useVisitClipboard();
  const [error, setError] = useState(false);
  if (!send) return null;
  const discard = () => {
    if (useVisitClipboard.getState().offer === offer)
      useVisitClipboard.setState({ offer: undefined });
  };
  const share = async () => {
    setError(false);
    try {
      const text = await navigator.clipboard.readText();
      if (useVisitClipboard.getState().send === send && !send(text))
        setError(true);
    } catch {
      setError(true);
    }
  };
  const accept = async () => {
    setError(false);
    if (!offer?.valid()) return discard();
    try {
      if (await copySensitiveText(offer.text, t("settings.confirmCopyPrompt")))
        discard();
    } catch {
      setError(true);
    }
  };
  return (
    <div className="flex flex-wrap items-center gap-2">
      <Button size="sm" variant="outline" onClick={share}>
        {t("linkedView.sendClipboard")}
      </Button>
      {offer && (
        <>
          <Button size="sm" variant="outline" onClick={accept}>
            {t("linkedView.takeClipboard", { n: offer.text.length })}
          </Button>
          <Button size="sm" variant="ghost" onClick={discard}>
            {t("common.cancel")}
          </Button>
        </>
      )}
      {error && (
        <span role="alert" className="text-xs">
          {t("linkedView.clipboardError")}
        </span>
      )}
    </div>
  );
}
