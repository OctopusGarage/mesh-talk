import type { DeviceInfo } from "@/lib/api/chat";

const systems = {
  macos: "macOS",
  windows: "Windows",
  linux: "Linux",
  ubuntu: "Ubuntu",
  debian: "Debian",
  fedora: "Fedora",
  iphone: "iOS",
  ipad: "iPadOS",
  android: "Android",
  unknown: "",
};
export function deviceTitle(
  name: string | undefined,
  info: DeviceInfo | undefined,
  phone: boolean,
  fallback: string,
) {
  const platform = info?.platform;
  const defaultLinux =
    name === "linux" &&
    (platform === "ubuntu" || platform === "debian" || platform === "fedora");
  if (name && name !== platform && !defaultLinux) return name;
  if (platform === "macos") return "Mac";
  if (info?.platform === "iphone") return "iPhone";
  if (info?.platform === "ipad") return "iPad";
  return systemName(info, true) || name || (phone ? "PWA" : fallback);
}

export function systemName(info?: DeviceInfo, short = false) {
  if (!info || !systems[info.platform]) return "";
  const version =
    short && info.platform === "windows"
      ? info.systemVersion?.split(" ")[0]
      : info.systemVersion;
  return [systems[info.platform], version].filter(Boolean).join(" ");
}

export function deviceSummary(label: string, info?: DeviceInfo) {
  if (!info) return label;
  const name = deviceTitle(label, info, info.client === "pwa", label);
  const system = systemName(info, true);
  return [
    name,
    system !== name ? system : "",
    info.client === "pwa" ? "PWA" : "",
    info.channel === "dev"
      ? "DEV"
      : info.channel === "nightly"
        ? "Nightly"
        : "",
  ]
    .filter(Boolean)
    .join(" · ");
}

/** Keep compact IDs unambiguous even when names and the last six digits match. */
export function deviceIdHints(ids: Iterable<string>) {
  const distinct = new Set(ids);
  const counts = new Map<string, number>();
  for (const id of distinct) {
    const tail = id.slice(-6);
    counts.set(tail, (counts.get(tail) ?? 0) + 1);
  }
  const hints = new Map<string, string>();
  for (const id of distinct) {
    const tail = id.slice(-6);
    hints.set(id, counts.get(tail) === 1 ? tail : id);
  }
  return hints;
}
