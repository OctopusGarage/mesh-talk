import { ControlHint } from "@/components/ui/control-hint";
import { isMacOverlay } from "@/lib/platform";
import mark from "@/assets/default-icons/mark.svg";
import classic from "@/assets/default-icons/classic.png";
import { useAppBrand, useAppDisplayName } from "@/lib/appIconTheme";
import { cn } from "@/lib/utils";

/** Default Mesh Talk artwork or the active device-local brand. */
export interface LogoProps {
  /** Rendered size in px (square). Default 40. */
  size?: number;
  /** Use the launcher tile instead of the transparent mark. Default false. */
  tile?: boolean;
  className?: string;
  title?: string;
}

export function Logo({ size = 40, tile = false, className, title }: LogoProps) {
  const brand = useAppBrand((state) => state.png);
  const displayName = useAppDisplayName();
  const label = title ?? displayName;
  const source = brand
    ? `data:image/png;base64,${brand}`
    : tile
      ? classic
      : mark;

  return (
    <img
      src={source}
      alt={label}
      width={size}
      height={size}
      className={cn("shrink-0 object-contain", className)}
    />
  );
}

export function AppBrand() {
  const name = useAppDisplayName();
  return (
    <div
      className="sidebar-brand contents font-display font-semibold tracking-tight"
      data-tauri-drag-region
    >
      <Logo size={24} className="pointer-events-none" />
      <ControlHint
        content={<span className="break-all">{name}</span>}
        side="bottom"
      >
        <span
          tabIndex={isMacOverlay() ? 0 : undefined}
          className="min-w-0 truncate rounded-sm focus-visible:outline focus-visible:outline-2 focus-visible:outline-ring"
          data-tauri-drag-region
          title={name}
          dir="auto"
        >
          {name}
        </span>
      </ControlHint>
    </div>
  );
}
