import { useTranslation } from "react-i18next";
import type { BackupPreview } from "@/lib/api/recovery";

export function BackupContents({ preview }: { preview: BackupPreview }) {
  const { t } = useTranslation();
  return (
    <div className="space-y-1 text-xs leading-relaxed tabular-nums">
      {preview.migration && (
        <p>
          {t("recovery.portableCounts", {
            documents: preview.portable_documents,
            preferences: preview.portable_preferences,
          })}
        </p>
      )}
      <p>{t("recovery.contents", { count: preview.media_files })}</p>
      <p>
        {t("recovery.favoriteCounts", {
          favorites: preview.favorites,
          files: preview.favorite_files,
        })}
      </p>
      {(preview.missing_media > 0 || preview.missing_favorite_files > 0) && (
        <div className="rounded-md border border-border bg-muted px-3 py-2 font-medium">
          {preview.missing_media > 0 && (
            <p>
              {t("recovery.missingMedia", { count: preview.missing_media })}
            </p>
          )}
          {preview.missing_favorite_files > 0 && (
            <p>
              {t("recovery.missingFavoriteFiles", {
                count: preview.missing_favorite_files,
              })}
            </p>
          )}
        </div>
      )}
    </div>
  );
}
