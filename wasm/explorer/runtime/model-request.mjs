import { setTimeout as sleep } from "node:timers/promises";

const transientStatuses = new Set([408, 429, 500, 502, 503, 504]);

function retryable(error) {
  // Node fetch can report an abort during body consumption as AbortError.
  return error.name === "TimeoutError" || error.name === "AbortError" ||
    error instanceof TypeError && ["fetch failed", "terminated"].includes(error.message);
}

function retryDelay(response, fallback) {
  const retry = response.headers.get("retry-after");
  const seconds = /^\d+$/.test(retry) ? Number(retry)
    : Math.ceil((Date.parse(retry) - Date.now()) / 1000);
  return seconds > 0 ? seconds : fallback;
}

// A fresh deadline covers both headers and body on each attempt.
export async function requestModel(url, request = fetch, wait = sleep) {
  for (const fallback of [30, 90, 180, 0]) {
    let delay = fallback;
    try {
      const response = await request(url, { signal: AbortSignal.timeout(180_000) });
      if (response.ok) return new Uint8Array(await response.arrayBuffer());
      await response.body?.cancel();
      delay = retryDelay(response, fallback);
      if (!fallback || !transientStatuses.has(response.status) || delay > 300) {
        throw new Error(`${url}: HTTP ${response.status}`);
      }
    } catch (error) {
      if (!fallback || !retryable(error)) throw error;
    }
    console.warn(`Model download failed, retrying in ${delay}s`);
    await wait(delay * 1000);
  }
}
