import { deferredView } from "./deferredView";

export const VoiceCaptureDialog = deferredView(
  async () => (await import("./VoiceCaptureDialog")).VoiceCaptureDialog,
);
export const CameraCaptureDialog = deferredView(
  async () => (await import("./CameraCaptureDialog")).CameraCaptureDialog,
);
export const ScreenshotEditor = deferredView(
  async () => (await import("./ScreenshotEditor")).ScreenshotEditor,
);
export const ForwardDialog = deferredView(
  async () => (await import("./forwarding/ForwardDialog")).ForwardDialog,
);
export const ReactionSummaryDialog = deferredView(
  async () => (await import("./ReactionSummaryDialog")).ReactionSummaryDialog,
);
export const DiagnosticsDialog = deferredView<
  NonNullable<
    Parameters<typeof import("./DiagnosticsDialog").DiagnosticsDialog>[0]
  >
>(async () => (await import("./DiagnosticsDialog")).DiagnosticsDialog);
export const QRCodeSVG = deferredView(
  async () => (await import("qrcode.react")).QRCodeSVG,
);
export const CallWhiteboard = deferredView(
  async () => (await import("./CallWhiteboard")).CallWhiteboard,
);
