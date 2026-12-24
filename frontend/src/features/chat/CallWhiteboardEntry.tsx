import { useTranslation } from "react-i18next";
import { Presentation } from "lucide-react";
import { Button } from "@/components/ui/button";
import { useCallWhiteboard } from "@/store/callWhiteboard";
export function CallWhiteboardEntry({
  name,
  reopen,
}: {
  name: string;
  reopen: () => void;
}) {
  const { t } = useTranslation();
  const phase = useCallWhiteboard((s) => s.phase);
  const connectionLost = useCallWhiteboard((s) => s.connectionLost);
  const board = useCallWhiteboard.getState();
  if (phase === "ready")
    return (
      <Button
        variant="secondary"
        data-testid="whiteboard-invite"
        onClick={board.invite}
      >
        <Presentation />
        {t("whiteboard.invite")}
      </Button>
    );
  if (phase === "active")
    return (
      <Button data-board-action="reopen" variant="secondary" onClick={reopen}>
        <Presentation />
        {t("whiteboard.reopen")}
      </Button>
    );
  if (phase === "inviting")
    return (
      <>
        <span role="status" className="text-sm">
          {t("whiteboard.waiting")}
        </span>
        <Button variant="ghost" size="sm" onClick={board.decline}>
          {t("whiteboard.cancel")}
        </Button>
      </>
    );
  if (phase === "invited")
    return (
      <>
        <span role="status" className="text-sm">
          {t("whiteboard.invitation", { name })}
        </span>
        <Button
          size="sm"
          data-testid="whiteboard-accept"
          onClick={board.accept}
        >
          {t("whiteboard.accept")}
        </Button>
        <Button size="sm" variant="ghost" onClick={board.decline}>
          {t("whiteboard.decline")}
        </Button>
      </>
    );
  return connectionLost && phase === "unavailable" ? (
    <p role="status">{t("whiteboard.lost")}</p>
  ) : null;
}
