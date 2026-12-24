import { Button } from "@/components/ui/button";
import { cn } from "@/lib/utils";

export function CompatibilityNotice({
  message,
  help,
  refreshLabel,
  chooseLabel,
  onRefresh,
  onChoose,
  className,
}: {
  message: string;
  help: string;
  refreshLabel: string;
  chooseLabel?: string;
  onRefresh: () => void;
  onChoose?: () => void;
  className?: string;
}) {
  return (
    <div
      role="alert"
      data-testid="compatibility-notice"
      className={cn(
        "space-y-2 rounded-md border border-amber-300/70 bg-amber-50 p-3 text-xs text-amber-950 dark:border-amber-700/60 dark:bg-amber-950/20 dark:text-amber-100",
        className,
      )}
    >
      <p className="break-words">{message}</p>
      <p>{help}</p>
      <div className="flex flex-wrap gap-2">
        <Button variant="outline" size="sm" onClick={onRefresh}>
          {refreshLabel}
        </Button>
        {onChoose && chooseLabel && (
          <Button variant="ghost" size="sm" onClick={onChoose}>
            {chooseLabel}
          </Button>
        )}
      </div>
    </div>
  );
}
