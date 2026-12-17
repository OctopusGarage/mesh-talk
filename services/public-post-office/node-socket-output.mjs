// The self-hosted adapter owns the transport's queued bytes.
const maximumQueuedBytes = 512 * 1024;
const maximumFrameHeaderBytes = 10;

export function sendNodeOfficeFrame(socket, message) {
  if (socket.readyState !== 1) return;
  const nextBytes = Buffer.byteLength(message) + maximumFrameHeaderBytes;
  if (socket.bufferedAmount + nextBytes > maximumQueuedBytes) {
    socket.terminate();
    return;
  }
  socket.send(message);
}
