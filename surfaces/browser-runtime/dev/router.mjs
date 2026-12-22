// Runs the development router (dev/router) and asks it for invites.
import { spawn } from "node:child_process";
import { createInterface } from "node:readline";

export async function startRouter(binary) {
  const child = spawn(binary, { stdio: ["pipe", "pipe", "inherit"] });
  const lines = createInterface({ input: child.stdout })[Symbol.asyncIterator]();
  const read = async () => {
    const { value, done } = await lines.next();
    if (done) throw new Error("the router ended");
    const reply = JSON.parse(value);
    if (reply.error) throw new Error(reply.error);
    return reply;
  };
  const { router, relay } = await read();
  let last = Promise.resolve();
  /** One request at a time: replies come back in order. */
  const ask = (request) => {
    const reply = last.then(() => {
      child.stdin.write(`${JSON.stringify(request)}\n`);
      return read();
    });
    last = reply.catch(() => {});
    return reply;
  };
  return {
    router, relay,
    invite: async (device) => (await ask({ invite: device })).invite,
    revoke: (device) => ask({ revoke: device }),
    close: () => child.kill(),
  };
}
