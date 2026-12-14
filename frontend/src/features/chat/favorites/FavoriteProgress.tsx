import { lazy, Suspense, type ComponentProps } from "react";

const CopyProgress = lazy(async () => ({
  default: (await import("./CopyProgress")).CopyProgress,
}));

export function FavoriteProgress(props: ComponentProps<typeof CopyProgress>) {
  return (
    <Suspense fallback={null}>
      <CopyProgress {...props} />
    </Suspense>
  );
}
