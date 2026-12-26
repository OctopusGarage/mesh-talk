import { Button } from "@/components/ui/button";
import { cn } from "@/lib/utils";
import { X } from "lucide-react";

export function CompatibilityNotice({
  message,
  help,
  refreshLabel,
  chooseLabel,
  onRefresh,
  onChoose,
  onDismiss,
  dismissLabel,
  testId = "compatibility-notice",
  className,
}: {
  message: string;
  help?: string;
  refreshLabel: string;
  chooseLabel?: string;
  onRefresh: () => void;
  onChoose?: () => void;
  onDismiss?: () => void;
  dismissLabel?: string;
  testId?: string;
  className?: string;
}) {
  return (
    <div
      role="alert"
      data-testid={testId}
      className={cn(
        "space-y-2 rounded-md border border-amber-300/70 bg-amber-50 p-3 text-xs text-amber-950 dark:border-amber-700/60 dark:bg-amber-950/20 dark:text-amber-100",
        className,
      )}
    >
      <p className="break-words">{message}</p>
      {help && <p>{help}</p>}
      <div className="flex flex-wrap gap-2">
        <Button variant="outline" size="sm" onClick={onRefresh}>
          {refreshLabel}
        </Button>
        {onChoose && chooseLabel && (
          <Button variant="ghost" size="sm" onClick={onChoose}>
            {chooseLabel}
          </Button>
        )}
        {onDismiss && dismissLabel && (
          <Button
            variant="ghost"
            size="icon"
            className="ml-auto h-8 w-8 shrink-0"
            aria-label={dismissLabel}
            title={dismissLabel}
            onClick={onDismiss}
          >
            <X className="h-3.5 w-3.5" />
          </Button>
        )}
      </div>
    </div>
  );
}
