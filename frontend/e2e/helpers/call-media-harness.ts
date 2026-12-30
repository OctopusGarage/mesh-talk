import { expect, type Page } from "@playwright/test";

export type Harness = {
  injectAudioLoss: (fraction: number) => void;
  videoLimit: () => { bitrate: number; fps: number; upload: number };
  inputLog: () => string[];
  linkedActivity: () => {
    correctBinding: boolean;
    validTimes: boolean;
    host: boolean;
    control: boolean;
    route?: string;
    outcome: string;
  }[];
  clearLinkedActivity: () => void;
  linkedResources: () => {
    sources: number;
    enabledSources: number;
    observers: number;
    visits: number;
    connections: number;
    channels: number;
    players: number;
    input: boolean;
  };
  linkedStatus: () => {
    phase?: string;
    videoFailure?: string;
    endReason?: string;
    captureGeneration: number;
    iceFailed: boolean;
  };
  endVisitTrack: () => boolean;
  pauseInput: () => void;
  linked: (peer: string, host: boolean, control?: boolean) => Promise<boolean>;
  disconnectViewer: () => void;
  disconnectHost: () => boolean;
  revoke: () => void;
  removeLinkedPeer: () => Promise<void>;
  phase: () => string;
  iceFailed: () => boolean;
  everConnected: () => boolean;
  waitForConnection: () => Promise<void>;
  connectionWaiters: () => number;
  signal: (from: string, payload: string) => void;
  start: (target: string, video?: boolean, devices?: string[]) => Promise<void>;
  accept: () => Promise<void>;
  hangup: () => void;
  failConnection: (index: number) => void;
  stats: (
    connectionIndex?: number,
  ) => Promise<Record<string, number | boolean | string>>;
  history: () => Array<{
    outgoing: boolean;
    video: boolean;
    outcome: string;
    seconds: number | null;
  }>;
  cleaned: () => boolean;
  neverCaptured: () => boolean;
  playback: () => { playing: boolean; videoTracks: number; players: number };
};
declare global {
  interface Window {
    __callMediaHarness: Harness;
  }
}

export function readLinkedActivity(page: Page) {
  return page.evaluate(() => window.__callMediaHarness.linkedActivity());
}

// Inspect both ends before opening the next visit. Reusing an old visit
// or hiding a still-live track by detaching its player must fail the test.
export async function expectLinkedResources(
  viewer: Page,
  host: Page,
  state: "idle" | "prepared" | "controlling",
) {
  const idle = {
    sources: 0,
    enabledSources: 0,
    observers: 0,
    visits: 0,
    connections: 0,
    channels: 0,
    players: 0,
    input: false,
  };
  const prepared = { ...idle, sources: 1, observers: 1 };
  const active = { visits: 1, connections: 1, channels: 1 };
  const sample = (page: Page) =>
    page.evaluate(() => window.__callMediaHarness.linkedResources());
  const read = async () => {
    const [controller, source] = await Promise.all([
      sample(viewer),
      sample(host),
    ]);
    return { controller, source };
  };
  let last: Awaited<ReturnType<typeof read>> | undefined;
  await expect
    .poll(
      async () => {
        last = await read();
        return last;
      },
      { message: "Linked resources while " + state },
    )
    .toEqual(
      state === "controlling"
        ? {
            controller: { ...idle, ...active, players: 1 },
            source: { ...prepared, ...active, input: true },
          }
        : { controller: idle, source: state === "prepared" ? prepared : idle },
    );
  return last;
}

export async function prepareCallMedia(
  page: Page,
  url: string,
  id: string,
  tailscaleOnly = false,
  cameraUnavailable = false,
  candidateAddresses?: readonly string[],
  iceServers: RTCIceServer[] = [],
  linkedOnly = false,
  virtualDisplay = false,
) {
  await page.route("**/__call-media", (route) =>
    route.fulfill({
      contentType: "text/html",
      body: `<!doctype html><title>Call media verification</title><script type="module">
      import RefreshRuntime from '/@react-refresh';
      RefreshRuntime.injectIntoGlobalHook(window);
      window.$RefreshReg$ = () => {};
      window.$RefreshSig$ = () => type => type;
      window.__vite_plugin_react_preamble_installed__ = true;
      // Remote viewing uses its own player. Keep the ordinary call UI off
      // the management tunnel in linked-only physical tests.
      const dialog = ${JSON.stringify(linkedOnly)} ? null : await import('/e2e/call-dialog-harness.tsx');
      import { useCalls } from '/src/store/calls.ts';
      import { useChat } from '/src/store/chat.ts';
      import { useAuth } from '/src/store/auth.ts';
      import { useSettings } from '/src/store/settings.ts';
      const connections = [], tracks = [];
      // Retain the original handles for assertions even after the player is
      // removed or getSenders() can no longer expose a detached track.
      const visits = [], channels = [], observers = new Set();
      const live = track => track.readyState === 'live';
      if (${JSON.stringify(cameraUnavailable)}) {
        const capture = navigator.mediaDevices.getUserMedia.bind(navigator.mediaDevices);
        navigator.mediaDevices.getUserMedia = constraints => constraints.video
          ? Promise.reject(new DOMException('No test camera', 'NotFoundError'))
          : capture(constraints);
      }
      let iceFailed = false;
      const NativeConnection = window.RTCPeerConnection;
      window.RTCPeerConnection = class extends NativeConnection {
        constructor(options) {
          super(options);
          connections.push(this);
          this.addEventListener("track", ({track}) => visits.push(track));
          this.addEventListener("datachannel", ({channel}) => channels.push(channel));
          this.addEventListener("iceconnectionstatechange", () => {
            if (this.iceConnectionState === "failed") iceFailed = true;
          });
          this.addEventListener("connectionstatechange", () => {
            if (this.connectionState === "failed") iceFailed = true;
          });
        }
        createDataChannel(...args) {
          const channel = super.createDataChannel(...args);
          channels.push(channel);
          return channel;
        }
        get localDescription() {
          const description = super.localDescription;
          const addresses = ${JSON.stringify(candidateAddresses ?? [])};
          if (!description || (!${JSON.stringify(tailscaleOnly)} && !addresses.length)) return description;
          // Test-only path constraint: expose only Tailscale candidates to the
          // remote peer, then independently inspect the selected native pair.
          const sdp = description.sdp.split('\\r\\n').filter(line =>
            !line.startsWith('a=candidate:') || (addresses.length
              ? addresses.includes(line.split(' ')[4])
              : line.split(' ')[4]?.startsWith('100.'))
          ).join('\\r\\n');
          return new RTCSessionDescription({ type: description.type, sdp });
        }
      };
      const virtualDisplay = ${JSON.stringify(virtualDisplay)};
      const inputLog=[];
      let peerRemoved = false;
      let linkedPeer, viewPhase, endReason, videoFailure, prepared, views, viewer, inputSession;
      const callRows = new Map();
      let upload = 0;
      let injectedLoss;
      let reportNumber = 0;
      let captureGeneration = 0;
      window.__TAURI_INTERNALS__ = { transformCallback: () => 1, unregisterCallback: () => {}, invoke: async (command, args) => {
        if(command==='report_call_pressure') {
          upload = args.congested ? args.uploadKib : 0;
          return;
        }
        if(command==='watch_linked_display' && args.invalidated) {
          observers.add(++captureGeneration);
          return captureGeneration;
        }
        if(command==='unwatch_linked_display' && observers.delete(args.generation)) return;
        if(command==='verify_linked_controller' && args.peer===linkedPeer) return;
        if(command==='authorize_linked_input' && args.host && args.peer===linkedPeer && captureGeneration && args.generation===captureGeneration) return 'test-host';
        if(command==='linked_input' && args.packet.token==='test-host' && args.packet.peer===linkedPeer){
          const {input,session}=args.packet;
          if(input.kind==='begin' && !inputSession) inputSession=session;
          if(!session || session!==inputSession) throw new Error('Unexpected input visit');
          if(virtualDisplay && (input.kind==='point'||input.kind==='key')) await window.__testDisplayInput(input);
          if(input.kind!=='pulse')inputLog.push(input.action??input.key??input.kind);
          return;
        }
        if(command==='end_linked_input' && args.token==='test-host'){
          if(inputSession && (!args.session || inputSession===args.session)){
            inputSession=undefined;
            inputLog.push('end');
          }
          return;
        }
        if (command === 'get_device_sync_status' && linkedPeer) return peerRemoved ? [] : [{device_id: linkedPeer}];
        if (command === 'call_ice_servers') return window.__getCallIceServers ? window.__getCallIceServers() : ${JSON.stringify(iceServers)};
        if (command === 'put_account_document' && args.key.kind === 'call_history') {
          const key = JSON.stringify(args.key);
          const previous = callRows.get(key);
          if ((args.expected?.revision ?? 0) !== (previous?.revision ?? 0)) throw new Error('stale call summary');
          const revision = (previous?.revision ?? 0) + 1;
          callRows.set(key, {revision, summary:JSON.parse(atob(args.payloadBase64))});
          return {key:args.key, revision, writer_device:args.owner, content_hash:[revision]};
        }
        if (command === 'send_call_signal') return window.__deliverCallSignal(args);
        if (command === 'initiate_privacy_contact') return null;
        throw new Error('Unexpected IPC: ' + command);
      }};
      useAuth.setState({ user: { id: ${JSON.stringify(id)}, display_name: ${JSON.stringify(id)} } });
      useSettings.setState({ callsEnabled: true });
      useChat.setState({ ready: true, myAccountId: ${JSON.stringify(id)} });
      dialog?.mountCallDialog();
      let everConnected = false;
      useCalls.subscribe(state => {
        if (state.phase === 'connected') everConnected = true;
        for (const track of state.localStream?.getTracks() ?? []) {
          if (!tracks.includes(track)) tracks.push(track);
        }
      });
      let connectionWaiters = 0;
      window.__callMediaHarness = {
        waitForConnection: () => new Promise((resolve, reject) => {
          const callId = useCalls.getState().callId;
          if (!callId) { reject(new Error('No active call')); return; }
          connectionWaiters++;
          let unsubscribe = () => {};
          const check = state => {
            if (state.callId === callId && state.phase !== 'connected' &&
                !['idle', 'ended'].includes(state.phase)) return;
            unsubscribe();
            connectionWaiters--;
            if (state.callId === callId && state.phase === 'connected') resolve();
            else reject(new Error('Call ended before connection: ' + (state.endedReason ?? state.phase)));
          };
          unsubscribe = useCalls.subscribe(check);
          check(useCalls.getState());
        }),
        connectionWaiters: () => connectionWaiters,
        inputLog:()=>inputLog,
        // Keep IDs and timestamps inside the browser. Compare against the
        // fixture identities before returning the redacted evidence.
        linkedActivity: () => {
          const { owner, visits } = views.useLinkedActivity.getState();
          return visits.map(({peer, host, startedAt, endedAt, control, route, outcome}) => ({
            correctBinding: owner === useAuth.getState().user.id && peer === linkedPeer,
            validTimes: startedAt > 0 && startedAt <= endedAt && endedAt <= Date.now(),
            host, control, route, outcome,
          }));
        },
        clearLinkedActivity: () => views.clearLinkedActivity(useAuth.getState().user.id),
        linkedResources:()=>({
          sources: tracks.filter(live).length,
          enabledSources: tracks.filter(t => live(t) && t.enabled).length,
          observers: observers.size,
          visits: visits.filter(live).length,
          connections: connections.filter(pc => pc.connectionState !== 'closed').length,
          channels: channels.filter(channel => channel.readyState !== 'closed').length,
          players: document.querySelectorAll('video').length,
          input: !!inputSession,
        }),
        linkedStatus:()=>({phase:viewPhase,endReason,videoFailure,captureGeneration,iceFailed}),
        endVisitTrack: () => {
          const source = tracks[0];
          const visit = connections.at(-1)?.getSenders().find(s => s.track?.kind === 'video')?.track;
          if (!visit || source === visit || visit.readyState !== 'live') return false;
          // stop() ends the sender track without dispatching its ended event.
          visit.stop();
          return visit.readyState === 'ended' && source.readyState === 'live';
        },
        pauseInput:()=>prepared.pausePreparedInput(),
        linked: async (peer, host, control=false) => {
          linkedPeer = peer;
          prepared = await import('/src/store/preparedView.ts');
          views = await import('/src/store/linkedView.ts');
          const owner = useAuth.getState().user.id;
          if (host) {
            // Exercise the Windows host path with a simulated native picker and observer.
            Object.defineProperty(navigator,'userAgent',{configurable:true,value:'Windows NT 10.0'});
            const display = navigator.mediaDevices.getDisplayMedia?.bind(navigator.mediaDevices);
            navigator.mediaDevices.getDisplayMedia = async options => {
              const stream = virtualDisplay ? await display(options) : await navigator.mediaDevices.getUserMedia({video:true});
              const [track] = stream.getVideoTracks();
              tracks.push(track);
              const settings = track.getSettings();
              const clone = track.clone.bind(track);
              if(!virtualDisplay) track.getSettings = () => ({...settings,displaySurface:'monitor'});
              track.clone=()=>{
                const visit = clone();
                if(!virtualDisplay) visit.getSettings = track.getSettings;
                visits.push(visit);
                return visit;
              };
              return stream;
            };
            return (await prepared.prepareView(owner, peer,true))==='ready';
          }
          const {captureInput}=await import('/src/features/chat/linkedInputEvents.ts');
          let release;
          const video = document.createElement('video');
          video.tabIndex=0;
          video.autoplay = video.muted = true;
          document.body.append(video);
          const session = viewer = new views.LinkedView(peer, owner, false, ({phase,stream,control:active,endReason:reason,videoFailure:failure}) => {
            endReason = reason;
            videoFailure = failure;
            if(active&&!release)release=captureInput(video,input=>session.input(input),()=>session.close());
            if(!active&&release){release();release=null;}
            video.dataset.active=String(!!active);
            viewPhase = phase;
            if (phase === 'viewing') everConnected = true;
            if (phase === 'connecting' && stream && video.srcObject !== stream) {
              video.onloadeddata = () => session.firstFrame(stream, video);
              video.srcObject = stream;
            }
            if (phase === 'ended' || phase === 'failed') {
              video.srcObject = null;
              video.remove();
            }
          },undefined,control);
          const started=session.start();
          if(control&&started)await session.verify();
          return started;
        },
        disconnectViewer: () => viewer.close(),
        disconnectHost: () => {
          const before = prepared.usePreparedView.getState().status;
          if (!before?.disconnect) return false;
          before.disconnect();
          const after = prepared.usePreparedView.getState().status;
          return after?.phase === "ready" && !after.disconnect &&
            after.until === before.until && after.control === before.control &&
            after.peer === before.peer;
        },
        revoke: () => prepared.revokePreparedView(),
        removeLinkedPeer: async () => {
          const {notifySyncInvalidation} = await import('/src/lib/syncInvalidation.ts');
          peerRemoved = true;
          notifySyncInvalidation({owner:useAuth.getState().user.id, kind:'state', scope:'sync_status'});
        },
        phase: () => viewPhase ?? prepared?.usePreparedView.getState().status?.phase ?? useCalls.getState().phase,
        iceFailed: () => iceFailed,
        everConnected: () => everConnected,
        history: () => [...callRows.values()].map(row => row.summary),
        signal: (from, payload) => {
          prepared?.prepareIncomingView({from,payload});
          if (!views?.dispatchLinkedView({from,payload})) useCalls.getState().onSignal({from,payload},from);
        },
        start: (target, video = true, devices = [target]) => useCalls.getState().startCall({ name: target, accountId: target, deviceIds: devices }, video),
        accept: () => useCalls.getState().accept(),
        hangup: () => useCalls.getState().hangup(),
        // Inject the browser's terminal state notification on one established leg.
        failConnection: index => {
          const pc = connections[index];
          if (pc.connectionState !== 'connected') throw new Error('Expected connected leg');
          Object.defineProperty(pc, 'connectionState', { value: 'failed', configurable: true });
          pc.dispatchEvent(new Event('connectionstatechange'));
        },
        stats: async (connectionIndex = 0) => {
          const result = { audioSent: 0, audioReceived: 0, videoSent: 0, videoReceived: 0, dtls: false, videoFrames: 0, audioSamples: 0, audioEnergy: 0, audioLoss:0, audioPackets:0, rtt:0, localAddress: '', remoteAddress: '', remotePort: 0, localServer: '', relayProtocol: '', localType: '', remoteType: '' };
          const all = await connections[connectionIndex].getStats();
          for (const report of all.values()) {
            if (report.type === 'transport' && report.selectedCandidatePairId) {
              const pair = all.get(report.selectedCandidatePairId);
              result.rtt=pair.currentRoundTripTime ?? 0;
              result.relayProtocol = all.get(pair.localCandidateId)?.relayProtocol ?? '';
              result.localServer = (all.get(pair.localCandidateId)?.url ?? '').split('?')[0];
              result.localType = all.get(pair.localCandidateId)?.candidateType ?? '';
              result.remoteType = all.get(pair.remoteCandidateId)?.candidateType ?? '';
              result.localAddress = all.get(pair.localCandidateId)?.address ?? '';
              result.remoteAddress = all.get(pair.remoteCandidateId)?.address ?? '';
              result.remotePort = all.get(pair.remoteCandidateId)?.port ?? 0;
            }
            if (report.type === 'inbound-rtp') {
              if (report.kind === 'video') result.videoFrames += report.framesDecoded ?? 0;
              if (report.kind === 'audio') {
                result.audioSamples += report.totalSamplesReceived ?? 0;
                result.audioEnergy += report.totalAudioEnergy ?? 0;
                result.audioLoss+=report.packetsLost??0; result.audioPackets+=report.packetsReceived??0;
              }
            }
          }
          for (const entry of (await connections[connectionIndex].getStats()).values()) {
            if (entry.type === 'transport' && entry.dtlsState === 'connected') result.dtls = true;
            if (entry.kind === 'audio' || entry.kind === 'video') {
              if (entry.type === 'outbound-rtp') result[entry.kind + 'Sent'] += entry.bytesSent ?? 0;
              if (entry.type === 'inbound-rtp') result[entry.kind + 'Received'] += entry.bytesReceived ?? 0;
            }
          }
          return result;
        },
        injectAudioLoss: (fraction) => {
          if (injectedLoss === undefined) {
            const pc = connections[0];
            const read = pc.getStats.bind(pc);
            // Replace just the network feedback. Capture, RTP packet counters,
            // sender updates, audio playout and video decoding stay real.
            pc.getStats = async () => {
              const stats = new Map(await read());
              for (const [id, row] of [...stats]) {
                if (row.type === 'remote-inbound-rtp') stats.delete(id);
                if (row.type === 'candidate-pair')
                  stats.set(id, {...row,availableOutgoingBitrate:1000000});
                if (row.type === 'outbound-rtp' && row.kind === 'audio')
                  stats.set('feedback',{type:'remote-inbound-rtp',id:'feedback',localId:id,
                    reportsReceived: ++reportNumber, fractionLost:injectedLoss,roundTripTime:0.1});
              }
              return stats;
            };
          }
          injectedLoss = fraction;
        },
        videoLimit: () => {
          const sender = connections[0].getSenders().find(s=>s.track?.kind==='video');
          const encoding = sender.getParameters().encodings[0];
          return {bitrate:encoding.maxBitrate ?? 0,fps:encoding.maxFramerate ?? 0,upload};
        },
        playback: () => {
          const stream = useCalls.getState().remoteStream;
          const players = [...document.querySelectorAll('video,audio')].filter(player => stream && player.srcObject === stream);
          return {
            playing: players.length === 1 && !players[0].paused && !players[0].muted && players[0].currentTime > 0,
            videoTracks: stream?.getVideoTracks().length ?? 0,
            players: players.length,
          };
        },
        neverCaptured: () => !tracks.length && !connections.length,
        cleaned: () => tracks.length > 0 && tracks.every(track => track.readyState === 'ended') &&
          connections.every(connection => connection.connectionState === 'closed') &&
          useCalls.getState().localStream === null && useCalls.getState().remoteStream === null &&
          [...document.querySelectorAll('video,audio')].every(player => !player.srcObject),
      };
    </script>`,
    }),
  );
  await page.goto(`${url}/__call-media`);
  // The shipped UI loads a cold module graph over the physical fixture's SSH
  // tunnel too. Match chat-shell startup's budget, separately from call setup.
  await expect
    .poll(() => page.evaluate(() => Boolean(window.__callMediaHarness)), {
      timeout: 15_000,
    })
    .toBe(true);
}
