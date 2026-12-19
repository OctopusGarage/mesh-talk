import { memo } from "react";
import {
  Dialog,
  DialogContent,
  DialogTitle,
  DialogTrigger,
} from "@/components/ui/dialog";
import { useTranslation } from "react-i18next";

export const MomentBody = memo(function MomentBody({
  post,
  name,
  postKey,
  expanded,
  setExpanded,
  photo,
  setPhoto,
}: {
  post: { text: string; images: string[]; stamp: number };
  name: string;
  postKey: string;
  expanded: string;
  setExpanded: (key: string) => void;
  photo: string;
  setPhoto: (key: string) => void;
}) {
  const { t } = useTranslation();
  const chars = Array.from(post.text);
  return (
    <div className="ml-12 mt-2 space-y-2">
      {post.text && (
        <p dir="auto" className="selectable whitespace-pre-wrap break-words">
          {chars.length > 320 && expanded !== postKey
            ? chars.slice(0, 320).join("") + "…"
            : post.text}
        </p>
      )}
      {chars.length > 320 && (
        <button
          data-workspace-row={"expand:" + postKey}
          aria-expanded={expanded === postKey}
          className="text-sm text-primary"
          onClick={() => setExpanded(expanded === postKey ? "" : postKey)}
        >
          {t(expanded === postKey ? "moments.less" : "moments.more")}
        </button>
      )}
      {post.images.length > 0 && (
        <div className="flex gap-2">
          {post.images.map((image, i) => {
            const src = "data:image/jpeg;base64," + image;
            const label = t("moments.photo", { number: i + 1 });
            return (
              <Dialog
                key={i}
                open={photo === postKey + ":" + i}
                onOpenChange={(open) => setPhoto(open ? postKey + ":" + i : "")}
              >
                <DialogTrigger asChild>
                  <button
                    aria-label={[
                      label,
                      name,
                      new Date(post.stamp).toLocaleString(),
                    ].join(" · ")}
                    data-workspace-row={"photo:" + postKey + ":" + i}
                    className="min-w-0 cursor-zoom-in rounded-lg"
                  >
                    <img
                      alt={label}
                      loading="lazy"
                      decoding="async"
                      className="max-h-60 rounded-lg object-contain"
                      src={src}
                    />
                  </button>
                </DialogTrigger>
                <DialogContent
                  aria-describedby={undefined}
                  className="max-w-3xl"
                >
                  <DialogTitle className="break-words pr-8 [overflow-wrap:anywhere]">
                    {name} · {label}
                  </DialogTitle>
                  <img
                    alt={label}
                    className="mx-auto max-h-[65dvh] w-full object-contain"
                    src={src}
                  />
                </DialogContent>
              </Dialog>
            );
          })}
        </div>
      )}
    </div>
  );
});
