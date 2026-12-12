import { create } from "zustand";
import {
  parseDrawing,
  WHITEBOARD_AUTHOR_LIMIT,
  type WhiteboardDrawing,
  type WhiteboardObject,
  type WhiteboardAuthor,
} from "./callWhiteboardDrawing";
export * from "./callWhiteboardDrawing";

export const WHITEBOARD_CHANNEL = "mesh-talk.whiteboard.v1";
const FRAME_LIMIT = 16 * 1024;
const BUFFER_LIMIT = 128 * 1024;
type Phase =
  | "unavailable"
  | "ready"
  | "inviting"
  | "invited"
  | "active"
  | "ending"
  | "ended";
interface WhiteboardState {
  phase: Phase;
  available: boolean;
  connectionLost: boolean;
  boardId: string | null;
  peerAccountId: string | null;
  localAuthor: WhiteboardAuthor;
  objects: WhiteboardObject[];
  remotePreview: WhiteboardDrawing | null;
  invite(): void;
  accept(): void;
  decline(): void;
  end(): void;
  dismiss(): void;
  commit(drawing: WhiteboardDrawing): boolean;
  preview(drawing: WhiteboardDrawing | null): void;
  undo(): void;
}

const empty = { boardId: null, objects: [], remotePreview: null };
export function createCallWhiteboard() {
  let channel: RTCDataChannel | null = null;
  let clock = 0;
  let lastRemoteOrder = 0;
  let previewAt = -Infinity;
  let sentPreview = false;
  let remotePreviewAt = -Infinity;
  let finishTimer: ReturnType<typeof setTimeout> | null = null;
  function cancelFinishTimer() {
    if (finishTimer !== null) clearTimeout(finishTimer);
    finishTimer = null;
  }
  function close(preserve: boolean, unexpected = false) {
    cancelFinishTimer();
    const previous = channel;
    channel = null;
    if (previous) {
      previous.onopen =
        previous.onmessage =
        previous.onerror =
        previous.onclose =
          null;
      previous.close();
    }
    const { phase, connectionLost } = store.getState();
    const lost =
      preserve &&
      (connectionLost ||
        (unexpected && phase !== "unavailable" && phase !== "ended"));
    if (
      preserve &&
      (phase === "active" || phase === "ending" || phase === "ended")
    )
      store.setState({
        phase: "ended",
        available: false,
        connectionLost: lost,
        remotePreview: null,
      });
    else
      store.setState({
        ...empty,
        peerAccountId: null,
        phase: "unavailable",
        available: false,
        connectionLost: lost,
      });
  }
  function send(kind: string, fields: Record<string, unknown> = {}) {
    if (channel?.readyState !== "open") return false;
    try {
      const data = JSON.stringify({
        kind,
        board: store.getState().boardId,
        ...fields,
      });
      const contentFrame =
        kind === "add" || (kind === "preview" && fields.drawing !== null);
      // Reserve one frame for clearing a preview or ending a congested board.
      const maxBuffered = contentFrame
        ? BUFFER_LIMIT - FRAME_LIMIT
        : BUFFER_LIMIT;
      if (data.length > FRAME_LIMIT || channel.bufferedAmount > maxBuffered)
        return false;
      channel.send(data);
      return true;
    } catch {
      close(true, true);
      return false;
    }
  }
  // Ordered control must arrive or the board retires; previews may be discarded.
  function control(kind: string, fields?: Record<string, unknown>) {
    if (send(kind, fields)) return true;
    close(true, true);
    return false;
  }
  function add(
    drawing: WhiteboardDrawing,
    author: WhiteboardAuthor,
    order: number,
  ) {
    const obj = { ...drawing, author, order, id: author + "-" + order };
    store.setState(({ objects }) => ({
      objects: [...objects, obj].sort(
        (a, b) => a.order - b.order || (a.author < b.author ? -1 : 1),
      ),
    }));
  }
  function lastOwned(author: WhiteboardAuthor) {
    const objects = store.getState().objects.filter((o) => o.author === author);
    return objects[objects.length - 1];
  }
  function remove(id: string) {
    store.setState(({ objects }) => ({
      objects: objects.filter((o) => o.id !== id),
    }));
  }
  function hasRoom(author: WhiteboardAuthor) {
    return (
      store.getState().objects.filter((o) => o.author === author).length <
      WHITEBOARD_AUTHOR_LIMIT
    );
  }
  function startBoard(boardId: string, phase: "inviting" | "invited") {
    clock = lastRemoteOrder = 0;
    previewAt = remotePreviewAt = -Infinity;
    sentPreview = false;
    store.setState({ ...empty, boardId, phase });
  }
  const store = create<WhiteboardState>((set, get) => ({
    ...empty,
    phase: "unavailable",
    available: false,
    connectionLost: false,
    localAuthor: "caller",
    peerAccountId: null,
    invite() {
      if (get().phase !== "ready") return;
      startBoard(crypto.randomUUID(), "inviting");
      control("invite");
    },
    accept() {
      if (get().phase === "invited" && control("accept"))
        set({ phase: "active" });
    },
    decline() {
      if (
        (get().phase === "invited" || get().phase === "inviting") &&
        control("decline")
      )
        set({ ...empty, phase: "ready" });
    },
    end() {
      if (get().phase === "active" && control("end")) {
        const endingChannel = channel;
        const endingBoard = get().boardId;
        finishTimer = setTimeout(() => {
          if (
            channel === endingChannel &&
            get().boardId === endingBoard &&
            get().phase === "ending"
          )
            close(true, true);
        }, 5000);
        set({ phase: "ending", remotePreview: null });
      }
    },
    dismiss() {
      if (get().phase === "ended")
        set({ ...empty, phase: get().available ? "ready" : "unavailable" });
    },
    commit(input) {
      const { phase, localAuthor } = get();
      if (phase !== "active") return false;
      const drawing = parseDrawing(input);
      const order = clock + 1;
      if (
        !drawing ||
        !hasRoom(localAuthor) ||
        !send("add", { drawing, order })
      ) {
        get().preview(null);
        return false;
      }
      sentPreview = false;
      clock = order;
      add(drawing, localAuthor, order);
      return true;
    },
    preview(input) {
      if (get().phase !== "active") return;
      if (input === null) {
        if (sentPreview && control("preview", { drawing: null }))
          sentPreview = false;
        return;
      }
      const now = performance.now();
      if (now - previewAt < 50 || !hasRoom(get().localAuthor)) return;
      const drawing = parseDrawing(input);
      if (drawing && send("preview", { drawing })) {
        sentPreview = true;
        previewAt = now;
      }
    },
    undo() {
      if (get().phase !== "active") return;
      const item = lastOwned(get().localAuthor);
      if (item && control("undo", { id: item.id })) remove(item.id);
    },
  }));
  function receive(data: unknown) {
    if (typeof data !== "string" || data.length > FRAME_LIMIT) return;
    let msg;
    try {
      msg = JSON.parse(data);
    } catch {
      return;
    }
    if (!msg || typeof msg !== "object") return;
    const { localAuthor, phase, boardId } = store.getState();
    if (msg.kind === "hello") {
      if (!store.getState().available)
        store.setState({ available: true, phase: "ready" });
      return;
    }
    if (
      !store.getState().available ||
      typeof msg.board !== "string" ||
      !/^[a-z0-9-]{1,64}$/i.test(msg.board)
    )
      return;
    if (msg.kind === "invite") {
      if (
        phase === "ready" ||
        (phase === "inviting" && localAuthor === "callee")
      )
        startBoard(msg.board, "invited");
      else if (phase === "ended") control("decline", { board: msg.board });
      return;
    }
    if (msg.board !== boardId) return;
    if (phase === "inviting" && msg.kind === "accept")
      store.setState({ phase: "active" });
    if (
      (phase === "inviting" || phase === "invited" || phase === "active") &&
      msg.kind === "decline"
    ) {
      if (phase === "active")
        store.setState({ phase: "ended", remotePreview: null });
      else store.setState({ ...empty, phase: "ready" });
      return;
    }
    if (phase === "ending" && msg.kind === "end-ack") {
      cancelFinishTimer();
      store.setState({ phase: "ended" });
      return;
    }
    if (phase !== "active" && phase !== "ending") return;
    const remote = localAuthor === "caller" ? "callee" : "caller";
    switch (msg.kind) {
      case "end":
        cancelFinishTimer();
        control("end-ack");
        store.setState({ phase: "ended", remotePreview: null });
        break;
      case "undo": {
        const item = lastOwned(remote);
        if (item && item.id === msg.id) remove(item.id);
        break;
      }
      case "preview": {
        if (phase !== "active") break;
        if (msg.drawing === null) {
          if (store.getState().remotePreview)
            store.setState({ remotePreview: null });
          break;
        }
        const now = performance.now();
        if (now - remotePreviewAt < 25) break;
        remotePreviewAt = now;
        const drawing = parseDrawing(msg.drawing);
        if (drawing) store.setState({ remotePreview: drawing });
        break;
      }
      case "add": {
        const drawing = parseDrawing(msg.drawing);
        if (
          !drawing ||
          !hasRoom(remote) ||
          !Number.isSafeInteger(msg.order) ||
          msg.order <= lastRemoteOrder ||
          msg.order > clock + 1
        )
          return;
        lastRemoteOrder = msg.order;
        clock = Math.max(clock, msg.order);
        add(drawing, remote, msg.order);
        store.setState({ remotePreview: null });
        break;
      }
    }
  }
  function attach(
    next: RTCDataChannel,
    localAuthor: WhiteboardAuthor,
    peerAccountId: string | null,
  ) {
    if (
      channel ||
      next.label !== WHITEBOARD_CHANNEL ||
      !next.ordered ||
      next.maxRetransmits != null ||
      next.maxPacketLifeTime != null
    ) {
      next.close();
      return false;
    }
    channel = next;
    store.setState({ localAuthor, peerAccountId, connectionLost: false });
    next.onopen = () => {
      if (channel === next) control("hello");
    };
    next.onmessage = (e) => {
      if (channel === next) receive(e.data);
    };
    next.onclose = next.onerror = () => {
      if (channel === next) close(true, true);
    };
    if (next.readyState === "open") control("hello");
    return true;
  }
  function bindPeerAccount(account: string) {
    const state = store.getState();
    if (!state.peerAccountId && (channel || state.phase === "ended")) {
      store.setState({ peerAccountId: account });
    }
  }
  return { store, attach, close, bindPeerAccount };
}

export const callWhiteboard = createCallWhiteboard();
export const useCallWhiteboard = callWhiteboard.store;
