// One full native receiving pass in an isolated Wasm instance. The caller
// terminates this worker after success or failure; the live graph stays intact.
import init, { Explorer } from "./pkg/quipu_wasm_explorer.js";

onmessage = async ({ data: { bytes, source } }) => {
  let checked;
  try {
    await init();
    const load = Explorer.loadPendantWithProgress ?? Explorer.loadPendant ?? Explorer.loadQpack;
    checked = load.call(Explorer, new Uint8Array(bytes), source, new Date().toISOString(),
      text => postMessage({ type: "quipu:load-progress", ...JSON.parse(text) }));
    postMessage({ ok: true, result: JSON.parse(checked.loadReport()) });
  } catch (error) {
    postMessage({ ok: false, error: String(error?.message ?? error) });
  } finally { checked?.free(); }
};
