import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { mkdtemp, readFile, readdir, rm, writeFile } from "node:fs/promises";
import { join } from "node:path";
import test from "node:test";
import { fetchModel } from "./fetch-model.mjs";
import { requestModel } from "./model-request.mjs";

const model = Buffer.from("model");
const limited = retry => new Response("busy", {
  status: 429, headers: { "Retry-After": retry },
});

test("honors Retry-After in seconds and cancels the rate-limited body", async () => {
  const busy = limited("12");
  const replies = [busy, new Response(model)];
  const waits = [];
  const bytes = await requestModel("url", () => replies.shift(), ms => waits.push(ms));
  assert.deepEqual(Buffer.from(bytes), model);
  assert.equal(busy.bodyUsed, true);
  assert.deepEqual(waits, [12000]);
});

test("honors a retry time given as an HTTP date", async t => {
  t.mock.timers.enable({ apis: ["Date"], now: 0 });
  const replies = [limited(new Date(45000).toUTCString()), new Response()];
  const waits = [];
  await requestModel("url", () => replies.shift(), ms => waits.push(ms));
  assert.deepEqual(waits, [45000]);
});

test("permanent errors and excessive retry delays fail immediately", async () => {
  for (const status of [403, 404, 429]) {
    const response = status === 429 ? limited("600") : new Response(null, { status });
    await assert.rejects(requestModel("url", () => response, assert.fail),
      new RegExp(`HTTP ${status}`));
  }
});

test("timeout after a partial body retries the entire file with a fresh deadline", async t => {
  const signals = [];
  const timeout = t.mock.method(AbortSignal, "timeout", () => {
    const controller = new AbortController();
    signals.push(controller);
    return controller.signal;
  });
  const waits = [];
  const bytes = await requestModel("url", (_, { signal }) => {
    if (signals.length === 2) return new Response(model);
    return new Response(new ReadableStream({
      start(stream) {
        stream.enqueue(Buffer.from("partial"));
        signal.addEventListener("abort", () => stream.error(signal.reason));
      },
      pull() { signals[0].abort(new DOMException("partial", "TimeoutError")); },
    }));
  }, ms => waits.push(ms));
  assert.deepEqual(Buffer.from(bytes), model);
  assert.deepEqual(waits, [30000]);
  assert.equal(timeout.mock.callCount(), 2);
  for (const { arguments: [ms] } of timeout.mock.calls) {
    assert.ok(Number.isFinite(ms) && ms > 60000);
  }
});

test("rate limits, server errors and network timeouts share a bounded budget", async () => {
  for (const request of [
    () => new Response(null, { status: 429 }),
    () => new Response(null, { status: 503 }),
    () => { throw new DOMException("timeout", "TimeoutError"); },
    () => { throw new TypeError("fetch failed"); },
    () => ({ ok: true, arrayBuffer() { throw new TypeError("terminated"); } }),
  ]) {
    const waits = [];
    let calls = 0;
    await assert.rejects(requestModel("url", () => {
      calls++;
      return request();
    }, ms => waits.push(ms)), /HTTP 429|HTTP 503|timeout|fetch failed|terminated/);
    assert.equal(calls, 4);
    assert.deepEqual(waits, [30000, 90000, 180000]);
  }
});

const manifest = {
  model: "org/model", revision: "pinned", directory: "model",
  files: ["config.json", "onnx/file"].map(path => ({
    path, sha256: createHash("sha256").update(model).digest("hex"),
  })),
};

async function fixture(t) {
  const root = await mkdtemp(".model-test-");
  t.after(() => rm(root, { recursive: true, force: true }));
  return root;
}

test("cold cache, verified hit and selective repair of corrupt and missing files", async t => {
  const root = await fixture(t);
  const urls = [];
  const download = url => { urls.push(url); return model; };
  const base = "https://huggingface.co/org/model/resolve/pinned/";
  await fetchModel(manifest, root, download);
  assert.deepEqual(urls, [base + "config.json", base + "onnx/file"]);
  await fetchModel(manifest, root, assert.fail);
  const file = join(root, "model/onnx/file");
  for (const damage of [() => writeFile(file, "part"), () => rm(file)]) {
    await damage();
    urls.length = 0;
    await fetchModel(manifest, root, download);
    assert.deepEqual(urls, [base + "onnx/file"]);
    assert.deepEqual(await readFile(file), model);
  }
});

test("a late checksum or transport failure publishes nothing and removes staging", async t => {
  const root = await fixture(t);
  for (const fail of [() => Buffer.from("bad"), () => { throw new Error("timeout"); }]) {
    await assert.rejects(fetchModel(manifest, root, url =>
      url.endsWith("config.json") ? model : fail()), /checksum differs|timeout/);
    assert.deepEqual(await readdir(root), []);
  }
});
