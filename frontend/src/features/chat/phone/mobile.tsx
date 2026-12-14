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
import { CHUNK, WINDOW, MAX_ITEMS, validOrder } from "./transfer";
import {
  recordCameraClip,
  VIDEO_SECONDS,
  videoFormat,
} from "../attachments/mediaRecording";
import { photo, materialize, inspect, type Item, type Entry } from "./library";
import "./mobile.css";

const zh = /^zh|^yue/i.test(navigator.language);
document.documentElement.lang = zh ? "zh" : "en";
const label = (cn: string, en: string) => (zh ? cn : en);
const libraryStart = location.hash.startsWith("#library.");
const code = location.hash.slice(libraryStart ? 9 : 1);
history.replaceState(null, "", location.pathname);
type Target = { name: string; allowVideo: boolean; albums?: boolean };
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
export function Mobile() {
  const [phase, setPhase] = useState<
    "intro" | "pair" | "ready" | "done" | "end"
  >("intro");
  const [answer, setAnswer] = useState("");
  const [target, setTarget] = useState<Target>();
  const [error, setError] = useState("");
  const [review, setReview] = useState<Item>();
  const [library, setLibrary] = useState(libraryStart);
  const [entries, setEntries] = useState<Entry[]>([]);
  const [original, setOriginal] = useState(false);
  const [waiting, setWaiting] = useState(false);
  const [position, setPosition] = useState("");
  const offered = useRef<{ items: Entry[]; original: boolean } | null>(null);
  const batch = useRef<{
    items: Entry[];
    order: number[];
    cursor: number;
    original: boolean;
    remote: boolean;
  } | null>(null);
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
    setError(pending.current || batch.current ? uncertain : closed);
    pending.current = null;
    setReview(undefined);
    offered.current = null;
    batch.current = null;
    setEntries([]);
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
    if (phase !== "ready" || review || library) return;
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
  }, [front, phase, review, movie, library]);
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
      if (!libraryStart) {
        const permission = await navigator.mediaDevices.getUserMedia({
          video: { facingMode: "environment" },
          audio: false,
        });
        permission.getTracks().forEach((t) => t.stop());
      }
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
              if (Boolean(info.library) !== libraryStart) throw Error();
              initialized = true;
              setTarget(info);
              setAnswer("");
              setPhase("ready");
              arm(IDLE_MS);
              return;
            }
            if (event.data.startsWith("choose:")) {
              const offer = offered.current;
              const order = JSON.parse(event.data.slice(7));
              if (!offer || !validOrder(order, offer.items.length))
                throw Error();
              offered.current = null;
              setWaiting(false);
              arm(IDLE_MS);
              if (order.length)
                await startBatch(offer.items, order, offer.original, true);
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
              const active = batch.current;
              if (active && ++active.cursor < active.order.length) {
                await sendNext();
                return;
              }
              batch.current = null;
              setPosition("");
              setEntries([]);
              setReview(undefined);
              setPhase("done");
            } else {
              if (batch.current) {
                setEntries([]);
                setPosition("");
                batch.current = null;
              }
              setError(
                label(
                  "已停止。请先查看电脑上的聊天记录再重试。",
                  "Stopped. Check the chat before retrying.",
                ),
              );
            }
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
  async function loadFiles(files: FileList | null) {
    if (!files?.length || busy || ended()) return;
    const limit = target?.allowVideo && target.albums ? MAX_ITEMS : 1;
    setLibrary(true);
    setError("");
    setEntries([]);
    setOriginal(false);
    if (files.length > limit) {
      setError(
        label("最多选择 " + limit + " 项", "Choose up to " + limit + " items"),
      );
      return;
    }
    const selection = Array.from(files);
    setBusy(true);
    try {
      const items: Entry[] = [];
      for (const file of selection) {
        items.push(
          await inspect(file, !!target?.allowVideo, session.current.signal),
        );
        if (ended()) return;
      }
      setEntries(items);
    } catch {
      if (!ended()) setError(invalid);
    } finally {
      setBusy(false);
    }
  }
  function offer() {
    if (
      !entries.length ||
      !channel.current ||
      offered.current ||
      batch.current ||
      ended()
    )
      return;
    offered.current = { items: entries, original };
    setWaiting(true);
    setError("");
    arm(IDLE_MS);
    try {
      channel.current.send(
        "album:" +
          JSON.stringify(
            entries.map((e) => ({
              ...e.preview,
              original: original && /^image\/(jpeg|png)$/.test(e.file.type),
            })),
          ),
      );
    } catch {
      end();
    }
  }
  async function startBatch(
    items: Entry[],
    order: number[],
    original: boolean,
    remote: boolean,
  ) {
    if (ended() || batch.current || offered.current || !order.length) return;
    batch.current = { items, order, cursor: 0, original, remote };
    await sendNext();
  }
  async function sendNext() {
    const active = batch.current;
    if (!active || ended()) return;
    setProgress(0);
    setPosition(active.cursor + 1 + " / " + active.order.length);
    arm(60000);
    const index = active.order[active.cursor];
    try {
      const item = await materialize(active.items[index].file, active.original);
      if (ended()) return;
      submit(item, active.remote ? index : undefined);
    } catch {
      if (!ended()) {
        end();
        setError(
          label(
            "无法读取媒体。请先检查聊天记录再重新配对。",
            "Could not read media. Check the chat before pairing again.",
          ),
        );
      }
    }
  }
  function submit(review: Item | undefined, index?: number) {
    if (!review || !channel.current || pending.current || ended()) return;
    pending.current = review;
    setProgress(0);
    setError("");
    arm(60_000);
    try {
      channel.current.send(
        JSON.stringify({
          index,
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
          {libraryStart ? <ImagePlus size={44} /> : <Camera size={44} />}
          <h1>
            {libraryStart
              ? label("从手机选择", "From phone")
              : label("用手机拍摄", "Phone camera")}
          </h1>
          <p>
            {libraryStart
              ? label(
                  "仅连接自己的电脑。将下一屏的二维码对准电脑摄像头。只会分享你确认的内容。",
                  "Pair only with your computer. Show the next code to its camera. Only items you confirm will be shared.",
                )
              : label(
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
      {phase === "ready" && library && (
        <section className="album">
          {waiting || sending ? (
            <>
              <ImagePlus size={44} />
              <h1>
                {waiting
                  ? label("请在电脑上选择", "Choose on your computer") +
                    " · " +
                    entries.length
                  : label("正在传输", "Transferring") + " " + position}
              </h1>
              {sending && <progress value={progress} max={100} />}
              <p role="status">
                {waiting
                  ? label(
                      "仅分享了缩略图。请保持此页面打开。",
                      "Only previews shared. Keep this page open.",
                    )
                  : label("请保持此页面打开。", "Keep this page open.")}
              </p>
              <button onClick={end}>
                {label("取消并断开", "Cancel and disconnect")}
              </button>
            </>
          ) : busy ? (
            <p role="status">{label("正在准备预览…", "Preparing previews…")}</p>
          ) : (
            <>
              {!entries.length && <ImagePlus size={44} />}
              <h1>
                {entries.length
                  ? label("已选择 ", "Selected · ") + entries.length
                  : label("手机相册", "Phone library")}
              </h1>
              {entries.length ? (
                <div className="tiles">
                  {entries.map((entry, i) => (
                    <button
                      key={i}
                      aria-label={label("移除 ", "Remove ") + (i + 1)}
                      onClick={() =>
                        setEntries(entries.filter((e) => e !== entry))
                      }
                    >
                      <img src={entry.preview.thumb} alt="" />
                      {entry.preview.video && <Video className="clip" />}
                      <span>
                        <X size={16} />
                      </span>
                    </button>
                  ))}
                </div>
              ) : (
                <p>
                  {target?.allowVideo
                    ? label(
                        "选择最多 12 张照片或视频。确认前，内容只在手机上可见。",
                        "Choose up to 12 photos or videos. Nothing leaves your phone until you confirm.",
                      )
                    : label(
                        "此聊天仅支持单张照片。",
                        "Choose one photo for this protected message.",
                      )}
                </p>
              )}
              {error && <p role="alert">{error}</p>}
              {entries.length > 0 && (
                <>
                  {target?.allowVideo &&
                    target.albums &&
                    entries.some((e) =>
                      /^image\/(jpeg|png)$/.test(e.file.type),
                    ) && (
                      <div className="quality">
                        <label className="original">
                          <input
                            type="checkbox"
                            checked={original}
                            onChange={(e) => setOriginal(e.target.checked)}
                          />
                          {label("发送原图（JPEG、PNG）", "Original JPEG/PNG")}
                        </label>
                        <p>
                          {original
                            ? label(
                                "保留原文件，可能包含拍摄位置。",
                                "Original files may include location data.",
                              )
                            : label(
                                "转为 JPEG，不复制原照片的定位信息。",
                                "JPEG copies omit the original location metadata.",
                              )}
                        </p>
                      </div>
                    )}
                  {entries.some(
                    (e) =>
                      !e.preview.video &&
                      !/^image\/(jpeg|png)$/.test(e.file.type),
                  ) && (
                    <p className="conversion">
                      {label(
                        "其他格式的照片会转为静态 JPEG。",
                        "Other photo formats are sent as still JPEGs.",
                      )}
                    </p>
                  )}
                  <button
                    className="primary"
                    onClick={() =>
                      void startBatch(
                        entries,
                        entries.map((_, i) => i),
                        original,
                        false,
                      )
                    }
                  >
                    <Send />
                    {label("发送", "Send")} ({entries.length})
                  </button>
                  {target?.albums && (
                    <button
                      className="handoff"
                      onClick={offer}
                      aria-label={label("在电脑上挑选", "Review on computer")}
                    >
                      <strong>
                        {label("在电脑上挑选", "Review on computer")}
                      </strong>
                      <small>
                        {label(
                          "仅分享缩略图，稍后在电脑上发送",
                          "Share previews only. Send later on your computer.",
                        )}
                      </small>
                    </button>
                  )}
                </>
              )}
              <label
                className={entries.length ? "picker link" : "picker primary"}
              >
                {entries.length
                  ? label("重新选择", "Choose again")
                  : label("打开相册", "Open library")}
                <input
                  type="file"
                  aria-label={label("选择媒体", "Choose media")}
                  multiple={target?.allowVideo && target.albums}
                  accept={target?.allowVideo ? "image/*,video/*" : "image/*"}
                  onChange={(e) => {
                    void loadFiles(e.currentTarget.files);
                    e.currentTarget.value = "";
                  }}
                />
              </label>
              {!entries.length && (
                <button
                  className="link"
                  onClick={() => {
                    setLibrary(false);
                    setError("");
                  }}
                >
                  <Camera />
                  {label("拍摄", "Use camera")}
                </button>
              )}
            </>
          )}
        </section>
      )}
      {phase === "ready" && !library && (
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
              <button
                className="primary"
                disabled={sending}
                onClick={() => submit(review)}
              >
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
                    multiple={target?.allowVideo && target.albums}
                    onChange={(e) => {
                      void loadFiles(e.currentTarget.files);
                      e.currentTarget.value = "";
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
            {library
              ? label("继续选择", "Choose more")
              : label("继续拍摄", "Capture more")}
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
