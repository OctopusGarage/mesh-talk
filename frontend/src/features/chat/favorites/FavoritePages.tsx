import { Button } from "@/components/ui/button";

// Keep detail and receipt status readers below native admission capacity.
export const FILE_PAGE = 20;

export function FavoritePages({
  total,
  offset,
  change,
}: {
  total: number;
  offset: number;
  change: (offset: number) => void;
}) {
  if (total <= FILE_PAGE && !offset) return null;
  return (
    <div className="flex flex-wrap justify-center gap-1">
      {Array.from({ length: Math.ceil(total / FILE_PAGE) }, (_, i) => (
        <Button
          type="button"
          key={i}
          size="sm"
          variant={offset === i * FILE_PAGE ? "secondary" : "ghost"}
          aria-current={offset === i * FILE_PAGE ? "page" : undefined}
          onClick={() => change(i * FILE_PAGE)}
        >
          {i + 1}
        </Button>
      ))}
    </div>
  );
}
