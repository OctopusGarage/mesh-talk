// Describes shipped behavior for display and search. Only the feature owner
// can enable work or grant access. Stable features leave this catalog.
export const featureStages = {
  forum: {
    title: "nearby.title",
    alias: "earlyAccess.forumAlias",
    stage: "experimental",
    availability: "available",
    detail: "earlyAccess.forum",
  },
  moments: {
    title: "moments.title",
    alias: "moments.mine",
    stage: "experimental",
    availability: "available",
    detail: "moments.scope",
  },
  status: {
    title: "personalStatus.title",
    alias: "personalStatus.set",
    stage: "experimental",
    availability: "available",
    detail: "personalStatus.scope",
  },
  drive: {
    title: "meshDrive.title",
    alias: "earlyAccess.driveAlias",
    stage: "preview",
    availability: "available",
    detail: "earlyAccess.drive",
  },
  remoteControl: {
    title: "linkedView.access",
    alias: "linkedView.control",
    stage: "experimental",
    availability: "optIn",
    detail: "linkedView.detail",
  },
} as const satisfies Record<
  string,
  {
    title: string;
    alias?: string;
    stage: "experimental" | "preview";
    availability: "available" | "optIn";
    detail: string;
  }
>;
export type EarlyFeature = keyof typeof featureStages;
export const earlyFeatures = Object.keys(featureStages) as EarlyFeature[];
