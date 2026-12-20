import { setTimeout as sleep } from "node:timers/promises";

// Space retries over five minutes when the server gives no retry time.
export async function requestModel(url, request = fetch, wait = sleep) {
  for (const fallback of [30, 90, 180, 0]) {
    const response = await request(url, { signal: AbortSignal.timeout(60_000) });
    if (response.status !== 429 || !fallback) return response;
    const retry = response.headers.get("retry-after");
    const seconds = /^\d+$/.test(retry) ? Number(retry)
      : Math.ceil((Date.parse(retry) - Date.now()) / 1000);
    if (seconds > 300) return response;
    await response.body?.cancel();
    const delay = seconds > 0 ? seconds : fallback;
    console.warn(`Model download rate limited, retrying in ${delay}s`);
    await wait(delay * 1000);
  }
}
