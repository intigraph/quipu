// The wasm store lives HERE, not on the main thread.
//
// Loading the repository pack — verify the manifest against the payload bytes,
// adopt the bundled shapes, import, promote — takes several seconds of solid
// CPU on a 61k-triple artifact. On the main thread that is a frozen tab with no
// way to draw a progress line, so the page could not even tell you what it was
// busy doing. Queries and edits are fast (tens of ms) but ride the same channel
// so there is one place the store is touched from.
//
// Commands arrive as {id, cmd, ...args}; replies as {id, ok, result} or
// {id, ok: false, error}.
import init, { Explorer, explorerVersion, validateShapes, remoteLabel } from "./pkg/quipu_wasm_explorer.js";

import { BrowserSemanticSearch, BrowserRemoteProvider, BrowserFederatedProvider } from "./pkg/runtime/browser-runtime.mjs";

import { initializeEngine, restoreDefault } from "./default-store.js";

const ready = initializeEngine(init);
let explorer = null;
let semantic = null;
let loadedPack = null;

const need = () => {
  if (!explorer) throw new Error("no pack loaded");
  return explorer;
};

// Native i64 values and transaction IDs can exceed Number's exact range.
// Recover those integer tokens before posting the structured-cloneable BigInt.
// Older JSON parsers must refuse rather than silently return a rounded value.
const parseEntityHistory = (text) => JSON.parse(text, (_key, value, context) => {
  if (typeof value !== "number" || !Number.isInteger(value) || Number.isSafeInteger(value)) return value;
  if (typeof context?.source !== "string") throw new Error("Lossless entity history requires JSON parse source support");
  return /^-?\d+$/.test(context.source) ? BigInt(context.source) : value;
});

onmessage = async (e) => {
  const { id, cmd, bytes, source, sparql, entity, predicate, value, episode } = e.data;
  try {
    const engineIdentity = await ready;
    switch (cmd) {
      case "version":
        return postMessage({ id, ok: true, result: JSON.parse(explorerVersion()) });

      case "load": {
        // Replacing a large graph must not keep two stores alive during full
        // receiving. The loader hides the old workbench before sending this
        // command; failed replacements must leave no freed store queryable.
        explorer?.free();
        explorer = null;
        semantic = null;
        loadedPack = null;
        // `new Date().toISOString()` is the receiver's clock, and that is the
        // right one: the import timestamp records when THIS reader took the
        // pack in, not when the producer built it. The producer's time is in
        // the manifest, and the page shows both.
        // The page's sources are committed, but its wasm is staged from the
        // newest RELEASE, which may predate the qpack -> pendant rename and so
        // export only `loadQpack` (aegis-fxpbys.3). Prefer the new name and
        // fall back to the old one until a release carrying it is out.
        const started = performance.now();
        const progress = phase => postMessage({ type: "quipu:load-progress", phase, elapsed_ms: performance.now() - started });
        const restored = e.data.defaultPack
          ? await restoreDefault(Explorer, bytes, source, engineIdentity, progress) : null;
        const load = Explorer.loadPendantWithProgress ?? Explorer.loadPendant ?? Explorer.loadQpack;
        const nextExplorer = restored?.explorer ?? load.call(
          Explorer,
          new Uint8Array(bytes),
          source,
          new Date().toISOString(),
          (text) => postMessage({ type: "quipu:load-progress", ...JSON.parse(text) }),
        );
        explorer = nextExplorer;
        loadedPack = { bytes, source };
        semantic = new BrowserSemanticSearch(explorer, {
          runtimeUrl: new URL("./pkg/runtime/transformers.mjs", import.meta.url).href,
          modelPath: new URL("./pkg/runtime/models/", import.meta.url).href,
          wasmPath: new URL("./pkg/runtime/", import.meta.url).href,
        });
        return postMessage({ id, ok: true, result: { ...JSON.parse(explorer.loadReport()),
          load_timings: restored ? [{ phase: "restore_default", duration_ms: performance.now() - started }]
            : JSON.parse(explorer.loadReport()).load_timings,
          defaultViews: restored?.views ?? null,
          receiving: restored?.receiving ?? { mode: "receiver-validated" } } });
      }

      case "validatePack": {
        need();
        if (!loadedPack) throw Error("No original pack to validate");
        // Full receiving needs its own Wasm memory: keeping the live store and
        // a second large receiver in one instance can trap. A temporary worker
        // also preserves local edits and releases the validation memory in full.
        const validator = new Worker(new URL("./validate-pack.js", import.meta.url), { type: "module" });
        try {
          const result = await new Promise((resolve, reject) => {
            validator.onmessage = ({ data }) => {
              if (data.type === "quipu:load-progress") return postMessage(data);
              if (data.ok) resolve(data.result);
              else reject(new Error(data.error));
            };
            validator.onerror = event => { event.preventDefault(); reject(new Error(event.message)); };
            validator.onmessageerror = () => reject(new Error("Cannot read pack validation response"));
            // Clone, rather than transfer, the original bytes: retries and
            // subsequent validation must still have the original pack.
            validator.postMessage(loadedPack);
          });
          return postMessage({ id, ok: true, result });
        } finally { validator.terminate(); }
      }

      case "capabilities":
        need();
        return postMessage({ id, ok: true, result: semantic.capabilities() });
      case "search":
        need();
        return postMessage({ id, ok: true, result: await semantic.search(e.data.query, e.data.limit ?? 10) });
      case "validate":
        return postMessage({ id, ok: true, result: JSON.parse(validateShapes(e.data.shapes, e.data.data)) });
      case "ontology":
        return postMessage({ id, ok: true, result: JSON.parse(need().ontology(e.data.input)) });
      case "remote": {
        const remote = new BrowserRemoteProvider({ remoteLabel }, e.data.options);
        return postMessage({ id, ok: true, result: await remote.query(sparql, e.data.graph) });
      }
      case "federate": {
        const remotes = e.data.remotes.map(options => new BrowserRemoteProvider({ remoteLabel }, options));
        const result = await new BrowserFederatedProvider(need(), remotes, e.data.floor ?? {}).query(sparql);
        return postMessage({ id, ok: true, result });
      }
      case "factHistory":
        if (typeof need().factHistory !== "function") throw new Error("This browser engine does not expose fact history; use a newer bundle. No history was inferred.");
        return postMessage({ id, ok: true, result: JSON.parse(need().factHistory(entity)) });
      case "query":
        return postMessage({ id, ok: true, result: JSON.parse(need().query(sparql)) });
      case "stats":
        return postMessage({ id, ok: true, result: JSON.parse(need().stats()) });

      case "set":
        return postMessage({ id, ok: true, result: JSON.parse(need().set(entity, predicate, value)) });
      case "retract":
        return postMessage({
          id, ok: true,
          result: JSON.parse(need().retract(entity, predicate ?? "", value ?? "")),
        });
      case "episode":
        return postMessage({ id, ok: true, result: JSON.parse(need().episode(episode)) });
      case "knot":
        return postMessage({ id, ok: true, result: JSON.parse(need().knot(e.data.input)) });
      case "shapes":
        return postMessage({ id, ok: true, result: JSON.parse(need().shapes(e.data.input)) });
      case "entityHistory":
        return postMessage({ id, ok: true, result: parseEntityHistory(need().entityHistory(e.data.iri)) });
      case "editLog":
        return postMessage({ id, ok: true, result: JSON.parse(need().editLog()) });

      // The delta from the pack this tab loaded to its current state, as the
      // `share-delta/v1` document the CLI already reads (aegis-8fdp8d). Not
      // computed in JS: the diff, the SPARQL validation and the delta_id are
      // quipu's, and a second implementation here would be a second producer of
      // one format.
      case "delta":
        return postMessage({ id, ok: true, result: JSON.parse(need().delta()) });

      case "exportManifest":
        return postMessage({ id, ok: true, result: JSON.parse(need().exportManifest()) });
      case "exportNtriples":
        return postMessage({ id, ok: true, result: need().exportNtriples() });
      case "exportPack": {
        // TRANSFERRED, not copied: re-exporting the repository pack is several
        // megabytes and structured-cloning it would hold two of them at once.
        const out = need().exportPack();
        return postMessage({ id, ok: true, result: out }, [out.buffer]);
      }

      default:
        throw new Error(`unknown cmd: ${cmd}`);
    }
  } catch (err) {
    postMessage({ id, ok: false, error: String(err?.message ?? err), validation: err?.validation });
  }
};
