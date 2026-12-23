import { setTimeout as sleep } from "node:timers/promises";

// Read the body here so a stalled transfer is retried like a stalled connection.
export async function fetchModel(url, init, get = fetch) {
  const response = await get(url, init);
  return response.ok ? new Response(await response.arrayBuffer(), response) : response;
}

// Space retries over five minutes when the server gives no retry time.
export async function requestModel(url, request = fetchModel, wait = sleep) {
  for (const fallback of [30, 90, 180, 0]) {
    let response;
    let reason;
    try {
      response = await request(url, { signal: AbortSignal.timeout(60_000) });
      if ((response.status !== 429 && response.status < 500) || !fallback) return response;
      reason = `HTTP ${response.status}`;
    } catch (error) {
      if (!fallback) throw error;
      reason = error.cause?.message ?? error.message;
    }
    const retry = response?.headers.get("retry-after");
    const seconds = /^\d+$/.test(retry) ? Number(retry)
      : Math.ceil((Date.parse(retry) - Date.now()) / 1000);
    if (seconds > 300) return response;
    await response?.body?.cancel();
    const delay = seconds > 0 ? seconds : fallback;
    console.warn(`Model download failed (${reason}), retrying in ${delay}s`);
    await wait(delay * 1000);
  }
}
