import { useState } from "react";
import { useTranslation } from "react-i18next";
import type { ForumDraft } from "./ForumEditor";
import { Radar } from "lucide-react";
import { deferredView } from "../deferredView";
import { FeatureTrigger } from "../FeatureStage";

const NearbyContents = deferredView(
  async () => (await import("./NearbyContents")).default,
  undefined,
  "page",
);

export function ForumShortcut({
  ready,
  onOpen,
}: {
  ready: boolean;
  onOpen: () => void;
}) {
  return (
    <FeatureTrigger
      feature="forum"
      icon={Radar}
      disabled={!ready}
      data-forum-shortcut=""
      onClick={onOpen}
      {...NearbyContents.intent}
    />
  );
}

export interface ForumPageProps {
  embedded?: boolean;
  onClose: () => void;
  parked: ForumDraft | null;
  setParked: (draft: ForumDraft | null) => void;
}
export function ForumPage(props: ForumPageProps) {
  const { t } = useTranslation();
  const [attempt, retry] = useState(0);
  return (
    <main
      data-nearby-board=""
      aria-label={t("earlyAccess.forumAlias")}
      className="flex min-w-0 flex-1 flex-col bg-background"
    >
      <NearbyContents
        cancelLoad={props.onClose}
        key={attempt}
        onRetry={() => retry((n) => n + 1)}
        {...props}
      />
    </main>
  );
}
