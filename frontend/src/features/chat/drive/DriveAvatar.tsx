import { Globe, Link } from "lucide-react";
import { GroupAvatar } from "@/components/GroupAvatar";
import { IdentityGlyph } from "@/components/identity";

type Identity = "account" | "group" | "office" | "public" | "bearer";

// Labels already name the source or recipient. Keep images out of control names.
export function DriveAvatar({
  kind,
  id,
  size = 24,
}: {
  kind: Identity;
  id: string;
  size?: number;
}) {
  return (
    <span
      aria-hidden="true"
      data-drive-avatar={kind}
      className="inline-flex shrink-0 items-center justify-center align-middle"
      style={{ width: size, height: size }}
    >
      {kind === "group" ? (
        <GroupAvatar channelId={id} size={size} />
      ) : kind === "public" || kind === "bearer" ? (
        <span className="grid size-full place-items-center rounded-lg bg-secondary text-primary">
          {kind === "public" ? <Globe size={16} /> : <Link size={16} />}
        </span>
      ) : (
        <IdentityGlyph
          seed={id}
          kind={kind === "office" ? "post-office" : "person"}
          size={size}
        />
      )}
    </span>
  );
}

export function SourceAvatar({
  source,
  device,
}: {
  source: string;
  device: string;
}) {
  return source === "office" ? (
    <DriveAvatar kind="office" id={device} />
  ) : (
    <DriveAvatar kind="account" id={source} />
  );
}
