import assert from "node:assert/strict";
import { createServer } from "node:net";
import { test } from "node:test";
import { freePort } from "./port.mjs";

test("a port that is taken is passed over for another one", async () => {
  const other = createServer();
  await new Promise((ready) => other.listen(0, "127.0.0.1", ready));
  const taken = other.address().port;
  const free = await freePort();
  const ports = [taken, taken, free, free + 1];
  try {
    // `free` was given to somebody already.
    const got = await freePort({ next: () => ports.shift() ?? 11000 + Math.floor(Math.random() * 19000) });
    assert.ok(![taken, free].includes(got), `${got} is in use`);
    const server = createServer();
    await new Promise((ready, fail) => server.once("error", fail).listen(got, "127.0.0.1", ready));
    server.close();
  } finally {
    other.close();
  }
});
