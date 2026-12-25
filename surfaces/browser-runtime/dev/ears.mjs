// Stands in for OpenRouter's realtime transcription: a WebSocket that takes sound and
// answers with text. Node has no WebSocket server of its own.
import { createHash } from "node:crypto";
import { once } from "node:events";
import { createServer } from "node:http";

/** `said(PIECES, OVER)` returns the text after so many pieces of sound. `refuse` is a
 *  status to refuse with. The next `breaks` connections end at the second piece, or if
 *  `atEnd`, when the sound is over. `talks` has what came: `{sound: [Buffer], closed}`. */
export async function ears() {
  const self = { said: () => "", refuse: 0, breaks: 0, atEnd: false, talks: [] };
  const open = new Set();
  const server = createServer().listen(0, "127.0.0.1");
  server.on("upgrade", (request, socket) => {
    if (self.refuse) return socket.end(`HTTP/1.1 ${self.refuse} No\r\ncontent-length: 0\r\n\r\n`);
    const accept = createHash("sha1").update(`${request.headers["sec-websocket-key"]}258EAFA5-E914-47DA-95CA-C5AB0DC85B11`);
    socket.write(`HTTP/1.1 101 Switching Protocols\r\nupgrade: websocket\r\nconnection: Upgrade\r\nsec-websocket-accept: ${accept.digest("base64")}\r\n\r\n`);
    const talk = { key: request.headers.authorization, sound: [], closed: false };
    const send = (frame) => {
      const body = Buffer.from(JSON.stringify(frame)); // Always short.
      socket.write(Buffer.concat([Buffer.from(body.length < 126 ? [0x81, body.length] : [0x81, 126, body.length >> 8, body.length & 255]), body]));
    };
    const tell = (over) => send({ result: { transcription: { transcript: self.said(talk.sound.length, over), isFinal: over } } });
    let buffer = Buffer.alloc(0);
    open.add(socket);
    socket.on("close", () => open.delete(socket));
    socket.on("error", () => {});
    socket.on("end", () => { talk.closed = true; socket.end(); });
    socket.on("data", (more) => {
      buffer = Buffer.concat([buffer, more]);
      for (;;) {
        if (buffer.length < 2) return;
        let size = buffer[1] & 127, at = 2;
        if (size === 126) { if (buffer.length < 4) return; size = buffer.readUInt16BE(2); at = 4; }
        if (size === 127) { if (buffer.length < 10) return; size = Number(buffer.readBigUInt64BE(2)); at = 10; }
        if (buffer.length < at + 4 + size) return;
        const mask = buffer.subarray(at, at + 4), body = Buffer.from(buffer.subarray(at + 4, at + 4 + size));
        for (let i = 0; i < size; i++) body[i] ^= mask[i % 4];
        const kind = buffer[0] & 15;
        buffer = buffer.subarray(at + 4 + size);
        if (kind === 8) return socket.end();
        if (kind !== 1) continue;
        const frame = JSON.parse(body);
        // The adapter keeps connections ready that nobody talks on yet.
        if (frame.transcribeConfig) self.talks.push(talk);
        if (self.breaks && (self.atEnd ? frame.closeStream : talk.sound.length === 1)) {
          self.breaks--;
          return socket.destroy();
        }
        if (frame.audioChunk && !talk.quiet) { talk.quiet = true; continue; } // It begins with silence.
        if (frame.audioChunk) { talk.sound.push(Buffer.from(frame.audioChunk.content, "base64")); tell(false); }
        if (frame.closeStream) { tell(true); send({ result: { usage: {} } }); }
      }
    });
  });
  await once(server, "listening");
  return Object.assign(self, { url: `ws://127.0.0.1:${server.address().port}/realtime`, close: () => server.close(),
    /** Ends all connections. */
    drop() { for (const socket of open) socket.destroy(); } });
}
