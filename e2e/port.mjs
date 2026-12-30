// A port nobody uses, for a server that a test starts.
//
// Ports the system hands out by itself (32768 and up on Linux, 49152 and up
// elsewhere) are left alone: a browser's next connection could take one
// between this look and the server's start.
import { createServer } from "node:net";

const [FIRST, LAST] = [11000, 29999];
const given = new Set();
const any = () => FIRST + Math.floor(Math.random() * (LAST - FIRST + 1));

const isFree = (port, host) =>
  new Promise((resolve) => {
    const probe = createServer();
    probe.once("error", () => resolve(false));
    probe.listen({ port, host, exclusive: true }, () => probe.close(() => resolve(true)));
  });

/// A free port on `host`, never the same one twice. `next` says which to try.
export async function freePort({ host = "127.0.0.1", next = any } = {}) {
  for (let tries = 0; tries < 200; tries++) {
    const port = next();
    if (given.has(port) || !(await isFree(port, host))) continue;
    given.add(port);
    return port;
  }
  throw new Error(`no free port on ${host} from ${FIRST} to ${LAST}`);
}
