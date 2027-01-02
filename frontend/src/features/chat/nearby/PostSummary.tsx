import { ImageIcon } from "lucide-react";
import { useTranslation } from "react-i18next";
import { postSummary } from "./postPresentation";

export function PostSummary({
  preview,
  chips,
}: {
  preview: string;
  chips?: string[];
}) {
  const { t } = useTranslation();
  const { title, excerpt, image } = postSummary(preview, chips);
  return (
    <span className="grid min-w-0 gap-1">
      <strong
        dir="auto"
        className="line-clamp-2 break-words text-base font-semibold leading-snug"
      >
        {title || t(image ? "nearby.photoPost" : "nearby.untitled")}
      </strong>
      {excerpt && (
        <span
          dir="auto"
          className="line-clamp-2 break-words text-sm leading-5 text-muted-foreground"
        >
          {excerpt}
        </span>
      )}
      {image && (
        <span className="inline-flex w-fit items-center gap-1.5 rounded-md bg-muted px-2 py-0.5 text-xs text-muted-foreground">
          <ImageIcon size={13} />
          {t("message.image")}
        </span>
      )}
    </span>
  );
}
