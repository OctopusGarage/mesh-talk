// A test-only UDP NAT on the carrier machine. Both destinations are fixed by
// the fixture. Loss affects RTP/RTCP only, leaving ICE and DTLS untouched.
import { createSocket, type Socket } from "node:dgram";
import { once } from "node:events";

export class GroupVoiceLoss {
  private readonly sockets: Socket[] = [];
  private dropped = 0;
  enabled = false;
  get droppedPackets() {
    return this.dropped;
  }
  async map(
    port: number,
    bind: string,
    remoteIp: string,
  ): Promise<[string, number]> {
    const outside = createSocket("udp4"),
      inside = createSocket("udp4");
    this.sockets.push(outside, inside);
    const ready = Promise.all([
      once(outside, "listening"),
      once(inside, "listening"),
    ]);
    outside.bind(0, bind);
    inside.bind(0, "127.0.0.1");
    await ready;
    let remotePort = 0,
      sequence = 0;
    const drop = (data: Buffer) => {
      if (!this.enabled || data[0] < 128 || data[0] >= 192) return false;
      if (++sequence % 4 !== 0) return false;
      this.dropped++;
      return true;
    };
    outside.on("message", (data, peer) => {
      if (peer.address !== remoteIp || (remotePort && peer.port !== remotePort))
        return;
      remotePort = peer.port;
      if (!drop(data)) inside.send(data, port, "127.0.0.1");
    });
    inside.on("message", (data, peer) => {
      if (
        peer.address === "127.0.0.1" &&
        peer.port === port &&
        remotePort &&
        !drop(data)
      )
        outside.send(data, remotePort, remoteIp);
    });
    return [bind, outside.address().port];
  }
  close() {
    for (const socket of this.sockets) socket.close();
  }
}
