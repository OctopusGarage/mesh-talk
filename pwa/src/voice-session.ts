import { liveCall } from "./live-call.js";
import type { Binding } from "./device.js";
import type { Contact } from "./recipient.js";
import type { Office, SigningDevice } from "./office-request.js";
import { hex } from "./wire.js";

type Route = {
  office: Office;
  peer: Contact;
  device: SigningDevice & {
    exchange: CryptoKeyPair;
    certificate: Binding["certificate"];
  };
  socket: AbortSignal;
};

export function voiceSession(
  t: Translate,
  remember: (sheet: HTMLDialogElement) => void,
) {
  const button = document.querySelector<HTMLButtonElement>("#audio-call")!;
  const sheet = document.querySelector<HTMLDialogElement>("#voice-session")!;
  const start = sheet.querySelector<HTMLButtonElement>("#voice-start")!;
  const path = sheet.querySelector<HTMLElement>("#voice-path")!;
  const transport = sheet.querySelector<HTMLSelectElement>("#voice-transport")!;
  const issuer = sheet.querySelector<HTMLElement>("#voice-issuer")!;
  const check = sheet.querySelector<HTMLButtonElement>("#voice-check")!;
  const wait = sheet.querySelector<HTMLButtonElement>("#voice-wait")!;
  const end = sheet.querySelector<HTMLButtonElement>("#voice-end")!;
  const state = sheet.querySelector<HTMLElement>("#voice-state")!;
  const output = sheet.querySelector<HTMLAudioElement>("#voice-output")!;
  let route: Route | undefined;
  let stop: (() => void) | undefined;
  function close() {
    stop?.();
    sheet.close();
  }
  sheet.onclose = () => {
    if (!sheet.open) stop?.();
  };
  sheet.oncancel = end.onclick = close;
  button.onclick = () => {
    if (!route || route.socket.aborted) return;
    delete state.dataset.access;
    sheet.querySelector("h2")!.textContent =
      route.peer.name + " · " + route.peer.device.slice(-8);
    state.textContent = t(
      "First time? Test the microphone on each device. Then allow a call on one and call from the other. Audio starts when connected and stops when you leave.",
      "首次使用请先在两端测试麦克风。一端允许接听，另一端再呼叫。接通后开启语音，离开此页面即挂断。",
    );
    check.hidden = start.hidden = wait.hidden = false;
    end.textContent = t("Cancel", "取消");
    transport.value = "direct";
    path.hidden = false;
    const host = new URL(route.office.url).host;
    issuer.textContent = t(
      "Allowing relay lets " +
        host +
        " provide TURN servers for this call. They can see your IP address.",
      "允许中继后，" +
        host +
        " 可为本次通话提供 TURN 服务器。中继服务器可见你的 IP 地址。",
    );
    sheet.showModal();
    remember(sheet);
  };

  function microphoneFailure(error: unknown) {
    const name = error instanceof Error ? error.name : "";
    state.dataset.access =
      name === "NotAllowedError" ? "blocked" : "unavailable";
    if (name === "NotAllowedError")
      return t(
        "Allow the microphone in site or system settings, then test again.",
        "请在网站或系统设置中允许使用麦克风，返回后重新测试。",
      );
    if (name === "NotFoundError")
      return t(
        "No microphone found. Connect one and test again.",
        "未找到麦克风，请连接后重新测试。",
      );
    if (name === "NotReadableError")
      return t(
        "Close other apps using the microphone and retry.",
        "请关闭占用麦克风的其他应用后重试。",
      );
    return t(
      "Microphone unavailable. Check the device and retry.",
      "麦克风不可用，请检查设备后重试。",
    );
  }

  // Browsers may limit local ICE candidates before microphone permission.
  // A deliberate local check never attaches a track to a network connection.
  check.onclick = async () => {
    if (
      stop ||
      !sheet.open ||
      document.hidden ||
      !route ||
      route.socket.aborted
    )
      return;
    const cancel = () => {
      stop = undefined;
    };
    stop = cancel;
    check.hidden = start.hidden = wait.hidden = true;
    delete state.dataset.access;
    state.textContent = t("Checking microphone…", "正在测试麦克风…");
    try {
      const stream = await navigator.mediaDevices.getUserMedia({ audio: true });
      const available = stream
        .getAudioTracks()
        .some((track) => track.readyState === "live");
      stream.getTracks().forEach((track) => track.stop());
      if (!available) throw Error("No microphone");
      if (stop === cancel) {
        state.dataset.access = "ready";
        state.textContent = t(
          "Microphone available. Test finished.",
          "麦克风可用，测试已结束。",
        );
      }
    } catch (error) {
      if (stop === cancel) state.textContent = microphoneFailure(error);
    } finally {
      if (stop === cancel) {
        stop = undefined;
        check.hidden = start.hidden = wait.hidden = false;
      }
    }
  };

  async function begin(caller: boolean) {
    const target = route;
    if (
      stop ||
      !target ||
      !sheet.open ||
      document.hidden ||
      target.socket.aborted
    )
      return;
    const mode = transport.value;
    path.hidden = true;
    const control = new AbortController();
    const { signal } = control;
    const connection = new RTCPeerConnection({ iceServers: [] });
    let microphone: MediaStream | undefined;
    let negotiated = false,
      requesting = false;
    const deadline = setTimeout(
      () => finish(t("Call timed out. Try again.", "通话超时，请重试。")),
      20000,
    );
    function finish(message?: string) {
      if (signal.aborted) return;
      control.abort();
      clearTimeout(deadline);
      connection.close();
      microphone?.getTracks().forEach((track) => track.stop());
      output.pause();
      output.srcObject = null;
      stop = undefined;
      if (message && sheet.open) {
        path.hidden = false;
        state.textContent = message;
        check.hidden = start.hidden = wait.hidden = false;
        end.textContent = t("Close", "关闭");
      }
    }
    stop = finish;
    check.hidden = start.hidden = wait.hidden = true;
    end.textContent = t("Hang up", "挂断");
    delete state.dataset.access;
    state.textContent = t("Connecting…", "正在连接…");
    function current() {
      return (
        !signal.aborted &&
        route === target &&
        !target?.socket.aborted &&
        sheet.open &&
        !document.hidden
      );
    }
    async function connect() {
      if (!current()) return finish();
      if (
        ["failed", "closed", "disconnected"].includes(
          connection.connectionState,
        )
      )
        return finish(t("Call ended.", "通话已结束。"));
      if (
        !negotiated ||
        requesting ||
        connection.connectionState !== "connected"
      )
        return;
      requesting = true;
      state.textContent = t(
        "Allow microphone access to speak.",
        "请允许使用麦克风。",
      );
      try {
        const stream = await navigator.mediaDevices.getUserMedia({
          audio: true,
        });
        if (!current()) {
          stream.getTracks().forEach((track) => track.stop());
          return finish();
        }
        microphone = stream;
        const [track] = stream.getAudioTracks();
        track.addEventListener("ended", close, { signal });
        const [audio] = connection.getTransceivers();
        if (audio.currentDirection !== "sendrecv")
          throw Error("No duplex audio");
        await audio.sender.replaceTrack(track);
        if (!current()) return finish();
        output.srcObject = new MediaStream([audio.receiver.track]);
        await output.play();
        if (!current()) return finish();
        clearTimeout(deadline);
        state.textContent = t(
          "Connected · Microphone on",
          "已接通 · 麦克风已开启",
        );
      } catch (error) {
        if (!current()) return finish();
        finish(
          !microphone
            ? microphoneFailure(error)
            : t(
                "Check microphone and audio permissions, then try again.",
                "请检查麦克风和音频权限后重试。",
              ),
        );
      }
    }
    connection.addEventListener("connectionstatechange", connect, { signal });
    try {
      const { office, peer, device } = target;
      const call = await liveCall({
        office,
        peer: peer.public,
        device,
        connection,
        signal,
        account: hex(device.certificate.account_ed25519_pub),
      });
      if (mode === "relay" || mode === "all") {
        try {
          await call.configureRelay(mode);
        } catch {
          return finish(
            t(
              "Relay access unavailable. Check this office’s TURN settings or choose direct only.",
              "无法获得中继授权。请检查此邮局的 TURN 设置，或选择仅直连。",
            ),
          );
        }
        if (!current()) return finish();
      }
      await call.negotiate(caller, () => {
        state.textContent = t(
          "Waiting for the other device…",
          "正在等待另一台设备…",
        );
      });
      if (!current()) return finish();
      state.textContent = t("Connecting…", "正在连接…");
      negotiated = true;
      await connect();
    } catch {
      finish(
        t(
          "Couldn’t connect. Allow the call on the other device and try again.",
          "连接失败，请在另一台设备上允许接听后重试。",
        ),
      );
    }
  }
  start.onclick = () => void begin(true);
  wait.onclick = () => void begin(false);
  function reset() {
    route?.socket.removeEventListener("abort", reset);
    route = undefined;
    button.hidden = true;
    close();
  }
  function select(next: Route) {
    if (route?.peer === next.peer && route.socket === next.socket) return;
    reset();
    if (
      next.socket.aborted ||
      !navigator.mediaDevices?.getUserMedia ||
      !globalThis.RTCPeerConnection
    )
      return;
    route = next;
    next.socket.addEventListener("abort", reset, { once: true });
    button.setAttribute("aria-label", t("Audio call", "语音通话"));
    button.hidden = false;
  }
  return {
    select,
    reset,
    closeIfOpen() {
      if (!sheet.open) return false;
      close();
      return true;
    },
  };
}
