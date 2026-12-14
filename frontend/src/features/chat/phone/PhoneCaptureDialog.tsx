import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { QRCodeSVG } from "qrcode.react";
import { Smartphone, Check, LoaderCircle } from "lucide-react";
import jsQR from "jsqr";
import {
  Dialog,
  DialogContent,
  DialogTitle,
  DialogDescription,
} from "@/components/ui/dialog";
import { Button } from "@/components/ui/button";
import { useAppLock } from "@/store/appLock";
import {
  describe,
  IDLE_MS,
  newSecret,
  PAIR_MS,
  PHONE_SITE,
  verifyAnswer,
} from "./pairing";
import { receiver, type AcceptCapture } from "./transfer";

export default function PhoneCaptureDialog({
  name,
  accept,
  onClose,
  allowVideo,
}: {
  name: string;
  accept: AcceptCapture;
  onClose: () => void;
  allowVideo: boolean;
}) {
  const { t } = useTranslation();
  const [attempt, retry] = useState(0);
  const [code, setCode] = useState("");
  const [phase, setPhase] = useState<
    | "starting"
    | "scan"
    | "connecting"
    | "connected"
    | "expired"
    | "failed"
    | "closed"
  >("starting");
  const camera = useRef<HTMLVideoElement>(null);
  const handler = useRef(accept);
  handler.current = accept;
  const terminate = useRef(() => {});
  useEffect(() => {
    const controller = new AbortController();
    const signal = controller.signal;
    let pc: RTCPeerConnection | undefined;
    let stream: MediaStream | undefined;
    let frame: number | undefined;
    let deadline = Date.now() + PAIR_MS;
    let timer: ReturnType<typeof setTimeout>;
    const live = () =>
      !signal.aborted && Date.now() < deadline && !useAppLock.getState().locked;
    const stopCamera = () => {
      if (frame !== undefined) window.clearTimeout(frame);
      stream?.getTracks().forEach((track) => track.stop());
      stream = undefined;
      if (camera.current) camera.current.srcObject = null;
    };
    const end = (reason?: "expired" | "failed" | "closed") => {
      if (signal.aborted) return;
      controller.abort();
      clearTimeout(timer);
      stopCamera();
      pc?.close();
      if (reason) {
        setPhase(reason);
        setCode("");
      }
    };
    terminate.current = () => end();
    const arm = (duration: number) => {
      clearTimeout(timer);
      deadline = Date.now() + duration;
      timer = setTimeout(() => end("expired"), duration);
    };
    const off = useAppLock.subscribe((s) => {
      if (s.locked) end("closed");
    });
    async function start() {
      setPhase("starting");
      setCode("");
      arm(PAIR_MS);
      const secret = newSecret();
      const peer = new RTCPeerConnection({ iceServers: [] });
      pc = peer;
      const channel = peer.createDataChannel("capture-v1");
      channel.binaryType = "arraybuffer";
      peer.onconnectionstatechange = () => {
        if (peer.connectionState === "failed") end("closed");
      };
      channel.onclose = () => end("closed");
      channel.onerror = () => end("failed");
      channel.onopen = () => {
        if (!live()) return end("expired");
        stopCamera();
        setCode("");
        setPhase("connected");
        arm(IDLE_MS);
        const receive = receiver(
          allowVideo,
          (bytes, format, current) => handler.current(bytes, format, current),
          (msg) => channel.send(msg),
          live,
        );
        channel.onmessage = (e) => {
          if (!live()) return end("expired");
          arm(IDLE_MS);
          void receive(e.data).catch(() => end("failed"));
        };
        channel.send(JSON.stringify({ name: name.slice(0, 128), allowVideo }));
      };
      const devices = await navigator.mediaDevices.enumerateDevices();
      if (!live()) return;
      const builtIn = devices.find(
        (d) =>
          d.kind === "videoinput" &&
          /facetime|built.in|integrated|internal/i.test(d.label),
      );
      const acquired = await navigator.mediaDevices.getUserMedia({
        video: builtIn?.deviceId
          ? { deviceId: { exact: builtIn.deviceId } }
          : { facingMode: "user" },
        audio: false,
      });
      if (!live()) {
        acquired.getTracks().forEach((track) => track.stop());
        return;
      }
      stream = acquired;
      const video = camera.current!;
      video.srcObject = stream;
      await video.play();
      const offer = await describe(peer, await peer.createOffer(), signal);
      if (!live()) return;
      setCode(PHONE_SITE + "#" + secret + "." + offer);
      setPhase("scan");
      const canvas = document.createElement("canvas");
      const ctx = canvas.getContext("2d", { willReadFrequently: true })!;
      const scan = async () => {
        if (!live()) return;
        const w = Math.min(video.videoWidth, 960);
        if (w && video.videoHeight) {
          canvas.width = w;
          canvas.height = Math.round(
            (w * video.videoHeight) / video.videoWidth,
          );
          ctx.drawImage(video, 0, 0, w, canvas.height);
          const image = ctx.getImageData(0, 0, w, canvas.height);
          const data = jsQR(image.data, w, canvas.height, {
            inversionAttempts: "dontInvert",
          })?.data;
          if (data?.startsWith("MT1.")) {
            const sdp = await verifyAnswer(secret, data).catch(() => null);
            if (!live()) return;
            if (sdp) {
              setPhase("connecting");
              setCode("");
              await peer.setRemoteDescription({ type: "answer", sdp });
              stopCamera();
              return;
            }
          }
        }
        frame = window.setTimeout(
          () => void scan().catch(() => end("failed")),
          240,
        );
      };
      await scan();
    }
    void start().catch(() => end("failed"));
    return () => {
      off();
      end();
    };
  }, [attempt, allowVideo, name]);
  const close = () => {
    terminate.current();
    onClose();
  };
  const failed =
    phase === "expired" || phase === "failed" || phase === "closed";
  return (
    <Dialog
      open
      onOpenChange={(open) => {
        if (!open) close();
      }}
    >
      <DialogContent
        className="max-h-[94dvh] max-w-md overflow-y-auto"
        onInteractOutside={(e) => e.preventDefault()}
      >
        <DialogTitle className="flex items-center gap-2">
          <Smartphone className="size-5 text-primary" />
          {t("cameraCapture.phone.open")}
        </DialogTitle>
        <DialogDescription className="break-words">
          {t("cameraCapture.phone.to", { name })}
        </DialogDescription>
        {code && (
          <QRCodeSVG
            value={code}
            size={336}
            marginSize={4}
            className="mx-auto h-auto w-full max-w-[336px] rounded-xl"
          />
        )}
        {phase === "connected" && (
          <Check className="mx-auto size-14 rounded-full bg-primary/10 p-3 text-primary" />
        )}
        {(phase === "starting" || phase === "connecting") && (
          <LoaderCircle className="mx-auto size-8 animate-spin text-primary motion-reduce:animate-none" />
        )}
        <div className="flex items-center gap-3">
          <video
            ref={camera}
            muted
            playsInline
            className={
              code
                ? "aspect-square w-20 shrink-0 -scale-x-100 rounded-xl bg-muted object-cover"
                : "hidden"
            }
          />
          <p
            role="status"
            className="text-sm leading-relaxed text-muted-foreground"
          >
            {t("cameraCapture.phone." + phase)}
          </p>
        </div>
        <div className="flex justify-end gap-2">
          <Button variant="outline" onClick={close}>
            {t(
              phase === "connected"
                ? "cameraCapture.phone.disconnect"
                : "common.cancel",
            )}
          </Button>
          {failed && (
            <Button onClick={() => retry((v) => v + 1)}>
              {t("cameraCapture.retry")}
            </Button>
          )}
        </div>
      </DialogContent>
    </Dialog>
  );
}
