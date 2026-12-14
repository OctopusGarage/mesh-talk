import { useCallback, useEffect, useRef, useState } from "react";
import { QRCodeSVG } from "qrcode.react";
import {
  Camera,
  SwitchCamera,
  Check,
  X,
  Send,
  RotateCcw,
  ImagePlus,
  Video,
} from "lucide-react";
import { describe, PAIR_MS, IDLE_MS, signAnswer, unpack } from "./pairing";
import { CHUNK, WINDOW, PHOTO_BYTES, type Format } from "./transfer";
import {
  recordCameraClip,
  VIDEO_BYTES,
  VIDEO_SECONDS,
  videoFormat,
} from "../attachments/mediaRecording";
import "./mobile.css";

const zh = /^zh|^yue/i.test(navigator.language);
document.documentElement.lang = zh ? "zh" : "en";
const label = (cn: string, en: string) => (zh ? cn : en);
const code = location.hash.slice(1);
history.replaceState(null, "", location.pathname);
type Target = { name: string; allowVideo: boolean };
type Item = { blob: Blob; format: Format };
const closed = label(
  "连接已结束。请在电脑上重新配对。",
  "Disconnected. Pair again on your computer.",
);
const uncertain = label(
  "连接中断。请先在电脑确认发送状态，避免重复发送。",
  "Connection lost. Check the chat before sending again.",
);
const invalid = label(
  "请选择 16 MiB 内的照片，或 60 秒、48 MiB 内的视频。",
  "Choose a photo up to 16 MiB or a clip up to 60 seconds and 48 MiB.",
);
async function photo(
  source: HTMLVideoElement | HTMLImageElement,
): Promise<Item> {
  const w =
    source instanceof HTMLVideoElement
      ? source.videoWidth
      : source.naturalWidth;
  const h =
    source instanceof HTMLVideoElement
      ? source.videoHeight
      : source.naturalHeight;
  if (!w || !h) throw Error();
  const canvas = document.createElement("canvas");
  const scale = Math.min(1, 4096 / Math.max(w, h));
  canvas.width = Math.round(w * scale);
  canvas.height = Math.round(h * scale);
  canvas.getContext("2d")!.drawImage(source, 0, 0, canvas.width, canvas.height);
  const blob = await new Promise<Blob | null>((done) =>
    canvas.toBlob(done, "image/jpeg", 0.91),
  );
  if (!blob || blob.size > PHOTO_BYTES) throw Error();
  return { blob, format: "jpg" };
}
async function selected(file: File, allowVideo: boolean): Promise<Item> {
  const url = URL.createObjectURL(file);
  try {
    if (
      file.type.startsWith("image/") &&
      file.type !== "image/svg+xml" &&
      file.size <= PHOTO_BYTES
    ) {
      const image = new Image();
      image.src = url;
      await image.decode();
      return await photo(image);
    }
    if (
      !allowVideo ||
      file.size > VIDEO_BYTES ||
      !/^video\/(mp4|webm|quicktime)$/.test(file.type)
    )
      throw Error();
    const media = document.createElement("video");
    await new Promise<void>((ok, fail) => {
      media.onloadedmetadata = () => ok();
      media.onerror = fail;
      media.preload = "metadata";
      media.src = url;
    });
    if (!(media.duration > 0 && media.duration <= VIDEO_SECONDS)) throw Error();
    return { blob: file, format: file.type === "video/webm" ? "webm" : "mp4" };
  } finally {
    URL.revokeObjectURL(url);
  }
}
export function Mobile() {
  const [phase, setPhase] = useState<
    "intro" | "pair" | "ready" | "done" | "end"
  >("intro");
  const [answer, setAnswer] = useState("");
  const [target, setTarget] = useState<Target>();
  const [error, setError] = useState("");
  const [review, setReview] = useState<Item>();
  const [src, setSrc] = useState("");
  const [front, setFront] = useState(false);
  const [movie, setMovie] = useState(false);
  const [busy, setBusy] = useState(false);
  const [running, setRunning] = useState<number>();
  const [progress, setProgress] = useState<number>();
  const [ready, setReady] = useState(false);
  const video = useRef<HTMLVideoElement>(null);
  const pc = useRef<RTCPeerConnection | null>(null);
  const channel = useRef<RTCDataChannel | null>(null);
  const stream = useRef<MediaStream | null>(null);
  const session = useRef(new AbortController());
  const record = useRef<AbortController | null>(null);
  const stop = useRef<() => void>(() => {});
  const pending = useRef<Item | null>(null);
  const sequence = useRef(1);
  const timer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);
  const ended = () => session.current.signal.aborted;
  function release() {
    stream.current?.getTracks().forEach((t) => t.stop());
    stream.current = null;
  }
  const end = useCallback(() => {
    if (ended()) return;
    session.current.abort();
    record.current?.abort();
    release();
    clearTimeout(timer.current);
    pc.current?.close();
    channel.current = null;
    pc.current = null;
    setError(pending.current ? uncertain : closed);
    pending.current = null;
    setReview(undefined);
    setTarget(undefined);
    setAnswer("");
    setPhase("end");
  }, []);
  function arm(ms: number) {
    clearTimeout(timer.current);
    timer.current = setTimeout(end, ms);
  }
  useEffect(() => {
    window.addEventListener("pagehide", end);
    return () => {
      window.removeEventListener("pagehide", end);
      end();
    };
  }, [end]);
  useEffect(() => {
    if (!review) {
      setSrc("");
      return;
    }
    const url = URL.createObjectURL(review.blob);
    setSrc(url);
    return () => URL.revokeObjectURL(url);
  }, [review]);
  useEffect(() => {
    if (phase !== "ready" || review) return;
    let live = true;
    const preview = video.current!;
    let frame: number | undefined;
    let timeout: ReturnType<typeof setTimeout> | undefined;
    function cleanup() {
      live = false;
      clearTimeout(timeout);
      if (frame !== undefined) preview.cancelVideoFrameCallback(frame);
      preview.srcObject = null;
      release();
    }
    function unavailable() {
      if (!live || ended()) return;
      cleanup();
      setReady(false);
      setError(
        label(
          "相机没有画面。请切换镜头或从相册选择。",
          "No camera preview. Try Flip or choose from Library.",
        ),
      );
    }
    setError("");
    setReady(false);
    navigator.mediaDevices
      .getUserMedia({
        video: {
          facingMode: front ? "user" : "environment",
          width: { ideal: movie ? 1280 : 1920 },
          height: { ideal: movie ? 720 : 1080 },
          frameRate: { max: 30 },
        },
        audio: false,
      })
      .then(async (acquired) => {
        if (!live || ended()) {
          acquired.getTracks().forEach((t) => t.stop());
          return;
        }
        stream.current = acquired;
        acquired
          .getVideoTracks()[0]
          .addEventListener("ended", unavailable, { once: true });
        preview.srcObject = acquired;
        timeout = setTimeout(unavailable, 10000);
        await preview.play();
        if (!live || ended()) return;
        const shown = () => {
          if (!live || ended()) return;
          clearTimeout(timeout);
          if (!preview.videoWidth || !preview.videoHeight) return unavailable();
          setReady(true);
        };
        if (typeof preview.requestVideoFrameCallback === "function")
          frame = preview.requestVideoFrameCallback(shown);
        else shown();
      })
      .catch(unavailable);
    return cleanup;
  }, [front, phase, review, movie]);
  async function pair() {
    if (phase !== "intro" || pc.current || ended()) return;
    setPhase("pair");
    arm(PAIR_MS);
    try {
      const [secret, offer, extra] = code.split(".");
      if (
        extra !== undefined ||
        window.self !== window.top ||
        !window.isSecureContext
      )
        throw Error();
      const peer = new RTCPeerConnection({ iceServers: [] });
      pc.current = peer;
      await peer.setRemoteDescription({
        type: "offer",
        sdp: await unpack(offer),
      });
      if (ended()) return;
      // Safari can suppress host candidates until capture permission is granted.
      const permission = await navigator.mediaDevices.getUserMedia({
        video: { facingMode: "environment" },
        audio: false,
      });
      permission.getTracks().forEach((t) => t.stop());
      if (ended()) return;
      peer.onconnectionstatechange = () => {
        if (peer.connectionState === "failed") end();
      };
      peer.ondatachannel = ({ channel: ch }) => {
        if (ch.label !== "capture-v1" || channel.current || ended()) {
          ch.close();
          return;
        }
        channel.current = ch;
        ch.onclose = end;
        ch.onerror = end;
        let initialized = false;
        let offset = 0;
        ch.onmessage = async (event) => {
          try {
            if (
              ended() ||
              typeof event.data !== "string" ||
              event.data.length > 1024
            )
              throw Error();
            if (!initialized) {
              const info = JSON.parse(event.data);
              if (
                typeof info.name !== "string" ||
                typeof info.allowVideo !== "boolean"
              )
                throw Error();
              initialized = true;
              setTarget(info);
              setAnswer("");
              setPhase("ready");
              arm(IDLE_MS);
              return;
            }
            const item = pending.current;
            if (!item) throw Error();
            const id = sequence.current;
            if (
              event.data ===
                (offset === 0 ? "ready:" + id : "more:" + offset) &&
              offset < item.blob.size
            ) {
              const block = await item.blob
                .slice(offset, offset + WINDOW)
                .arrayBuffer();
              if (ended()) return;
              for (let i = 0; i < block.byteLength; i += CHUNK)
                ch.send(block.slice(i, i + CHUNK));
              offset += block.byteLength;
              setProgress(Math.floor((offset / item.blob.size) * 100));
              arm(60_000);
              return;
            }
            if (
              offset !== item.blob.size ||
              !["queued:" + id, "refused:" + id].includes(event.data)
            )
              throw Error();
            sequence.current++;
            offset = 0;
            pending.current = null;
            setProgress(undefined);
            arm(IDLE_MS);
            if (event.data === "queued:" + id) {
              setReview(undefined);
              setPhase("done");
            } else
              setError(
                label(
                  "未加入发送队列，请查看电脑端。",
                  "Not queued. Check your computer.",
                ),
              );
          } catch {
            end();
          }
        };
      };
      const value = await signAnswer(
        secret,
        await describe(peer, await peer.createAnswer(), session.current.signal),
      );
      if (!ended()) setAnswer(value);
    } catch {
      end();
    }
  }
  async function shoot() {
    if (running !== undefined) {
      stop.current();
      return;
    }
    if (!ready || busy || !video.current || !stream.current) return;
    setBusy(true);
    setError("");
    try {
      if (movie) {
        const control = new AbortController();
        record.current = control;
        const file = await recordCameraClip(
          stream.current.getVideoTracks()[0],
          control.signal,
          (finish) => {
            stop.current = finish;
            setRunning(Date.now());
          },
          true,
        );
        if (file && !ended())
          setReview({
            blob: file,
            format: file.type === "video/webm" ? "webm" : "mp4",
          });
      } else {
        const item = await photo(video.current);
        if (!ended()) setReview(item);
      }
    } catch {
      if (!ended())
        setError(
          label(
            "拍摄失败，请检查相机、麦克风权限和文件大小。",
            "Capture failed. Check camera, microphone and size.",
          ),
        );
    } finally {
      setRunning(undefined);
      record.current = null;
      setBusy(false);
    }
  }
  function submit() {
    if (!review || !channel.current || pending.current || ended()) return;
    pending.current = review;
    setProgress(0);
    setError("");
    arm(60_000);
    try {
      channel.current.send(
        JSON.stringify({
          id: sequence.current,
          size: review.blob.size,
          format: review.format,
        }),
      );
    } catch {
      end();
    }
  }
  const exit = (
    <button
      className="icon"
      aria-label={label("断开连接", "Disconnect")}
      onClick={end}
    >
      <X />
    </button>
  );
  const sending = progress !== undefined;
  const canVideo = target?.allowVideo && !!videoFormat();
  return (
    <main>
      <header>
        {phase !== "end" && exit}
        <strong dir="auto">{target?.name || "Mesh Talk"}</strong>
        <i />
      </header>
      {phase === "intro" && (
        <section>
          <Camera size={44} />
          <h1>{label("用手机拍摄", "Phone camera")}</h1>
          <p>
            {label(
              "仅连接自己的电脑。允许使用相机后，将下一屏的二维码对准电脑摄像头。",
              "Pair only with your computer. Allow camera access, then show the next code to your computer camera.",
            )}
          </p>
          <button className="primary" disabled={!code} onClick={pair}>
            {label("开始配对", "Pair with computer")}
          </button>
        </section>
      )}
      {phase === "pair" && (
        <section>
          {answer ? (
            <>
              <QRCodeSVG value={answer} size={328} marginSize={4} />
              <p>
                {label(
                  "将此码对准电脑摄像头",
                  "Show this code to the computer camera",
                )}
              </p>
            </>
          ) : (
            <p>{label("正在连接…", "Connecting…")}</p>
          )}
        </section>
      )}
      {phase === "ready" && (
        <>
          <div className="screen">
            {review ? (
              src &&
              (review.format === "jpg" ? (
                <img src={src} alt={label("预览", "Preview")} />
              ) : (
                <video src={src} controls playsInline />
              ))
            ) : (
              <video
                ref={video}
                muted
                playsInline
                autoPlay
                className={front ? "front" : ""}
              />
            )}
            {!review && !ready && !error && (
              <span role="status" className="opening">
                {label("正在打开相机…", "Opening camera…")}
              </span>
            )}
            {running !== undefined && <Clock start={running} />}
          </div>
          {error && <p role="alert">{error}</p>}
          {review ? (
            <footer>
              <button
                disabled={sending}
                onClick={() => {
                  setReview(undefined);
                  setError("");
                }}
              >
                <RotateCcw />
                {label("重拍", "Retake")}
              </button>
              <button className="primary" disabled={sending} onClick={submit}>
                <Send />
                {sending
                  ? progress === 100
                    ? label("提交中…", "Submitting…")
                    : progress + "%"
                  : label("发送", "Send")}
              </button>
            </footer>
          ) : (
            <>
              <nav>
                <button
                  disabled={busy}
                  aria-pressed={!movie}
                  onClick={() => setMovie(false)}
                >
                  <Camera />
                  {label("照片", "Photo")}
                </button>
                {canVideo && (
                  <button
                    disabled={busy}
                    aria-pressed={movie}
                    onClick={() => setMovie(true)}
                  >
                    <Video />
                    {label("视频", "Video")}
                  </button>
                )}
              </nav>
              <footer className={running !== undefined ? "filming" : ""}>
                <label className="icon caption">
                  <ImagePlus />
                  <small>{label("相册", "Library")}</small>
                  <input
                    aria-label={label("选择媒体", "Choose media")}
                    disabled={busy}
                    type="file"
                    accept={target?.allowVideo ? "image/*,video/*" : "image/*"}
                    onChange={async (e) => {
                      const file = e.currentTarget.files?.[0];
                      e.currentTarget.value = "";
                      if (!file) return;
                      setBusy(true);
                      setError("");
                      try {
                        const item = await selected(file, !!target?.allowVideo);
                        if (!ended()) setReview(item);
                      } catch {
                        setError(invalid);
                      } finally {
                        setBusy(false);
                      }
                    }}
                  />
                </label>
                <button
                  className={
                    "shutter " +
                    (movie ? "movie " : "") +
                    (running !== undefined ? "recording" : "")
                  }
                  aria-label={
                    running !== undefined
                      ? label("停止", "Stop")
                      : movie
                        ? label("录像", "Record")
                        : label("拍照", "Take photo")
                  }
                  disabled={!ready || (busy && running === undefined)}
                  onClick={shoot}
                >
                  <span />
                  {running !== undefined && (
                    <small>{label("停止", "Stop")}</small>
                  )}
                </button>
                <button
                  className="icon caption"
                  aria-label={label("切换镜头", "Flip camera")}
                  disabled={busy}
                  onClick={() => setFront(!front)}
                >
                  <SwitchCamera />
                  <small>{label("翻转", "Flip")}</small>
                </button>
              </footer>
            </>
          )}
        </>
      )}
      {phase === "done" && (
        <section>
          <Check size={44} />
          <h1>{label("已提交到电脑", "Submitted to computer")}</h1>
          <p>
            {label(
              "可在聊天中查看发送状态。",
              "Check the chat for delivery status.",
            )}
          </p>
          <button className="primary" onClick={() => setPhase("ready")}>
            {label("继续拍摄", "Capture more")}
          </button>
        </section>
      )}
      {phase === "end" && (
        <section>
          <p role="status">{error}</p>
        </section>
      )}
    </main>
  );
}
function Clock({ start }: { start: number }) {
  const [seconds, setSeconds] = useState(0);
  useEffect(() => {
    const timer = setInterval(
      () =>
        setSeconds(
          Math.min(VIDEO_SECONDS, Math.floor((Date.now() - start) / 1000)),
        ),
      500,
    );
    return () => clearInterval(timer);
  }, [start]);
  return (
    <output>
      ● {Math.floor(seconds / 60)}:{String(seconds % 60).padStart(2, "0")} /
      1:00
    </output>
  );
}
