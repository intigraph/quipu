import assert from "node:assert/strict";
import test from "node:test";
import { requestModel } from "./model-request.mjs";

test("honors Retry-After and returns the successful response", async () => {
  const limited = new Response("busy", { status: 429, headers: { "Retry-After": "12" } });
  const ok = new Response("model");
  const replies = [limited, ok];
  const waits = [];
  assert.equal(await requestModel("url", () => replies.shift(), ms => waits.push(ms)), ok);
  assert.equal(limited.bodyUsed, true);
  assert.deepEqual(waits, [12000]);
});

test("persistent rate limits return the final error after bounded retries", async () => {
  const waits = [];
  const response = await requestModel("url", () => new Response(null, { status: 429 }),
    ms => waits.push(ms));
  assert.equal(response.status, 429);
  assert.deepEqual(waits, [30000, 90000, 180000]);
});

test("other errors and excessive retry delays are returned immediately", async () => {
  for (const status of [403, 429]) {
    const error = new Response(null, { status, headers: { "Retry-After": "600" } });
    assert.equal(await requestModel("url", () => error, assert.fail), error);
  }
});

test("honors a retry time given as an HTTP date", async t => {
  t.mock.timers.enable({ apis: ["Date"], now: 0 });
  const headers = { "Retry-After": new Date(45000).toUTCString() };
  const replies = [new Response(null, { status: 429, headers }), new Response()];
  const waits = [];
  const response = await requestModel("url", () => replies.shift(), ms => waits.push(ms));
  assert.equal(response.status, 200);
  assert.deepEqual(waits, [45000]);
});
