// Checkers stay on the visitor's machine: kept in the browser's Cache
// Storage, a checker is downloaded once, on first use of its language, and
// again only when a new version ships. A checker's file name carries its
// content hash (`name-<hash>.wasm`), so one name is one version and a kept
// copy never needs asking about. A new version replaces the old one, and a
// checker not used for 90 days is dropped.

const CACHE = "wasmplc-checkers";
const USED = "wasmplc.checkers.used";
const UNUSED_DAYS = 90;

function lastUsed() {
  try {
    return JSON.parse(localStorage.getItem(USED) ?? "{}");
  } catch {
    return {};
  }
}

/**
 * The checker's file, from the cache when it is there, else downloaded
 * and kept. Hand it to WebAssembly.compileStreaming.
 * @param {string} name the checker ("iecf", "micropython", "c")
 * @param {string} url its file, named `<name>-<hash>.wasm`
 */
export async function cachedResponse(name, url) {
  url = new URL(url, globalThis.location?.href).href;
  if (typeof caches === "undefined") return fetch(url);
  try {
    const cache = await caches.open(CACHE);
    const used = lastUsed();
    used[url] = Date.now();
    for (const request of await cache.keys()) {
      const old = request.url !== url && request.url.includes(`/${name}-`);
      const stale = Date.now() - (used[request.url] ?? 0) > UNUSED_DAYS * 864e5;
      if (old || stale) {
        await cache.delete(request);
        delete used[request.url];
      }
    }
    localStorage.setItem(USED, JSON.stringify(used));
    const kept = await cache.match(url);
    if (kept) return kept;
    const response = await fetch(url);
    if (response.ok) await cache.put(url, response.clone());
    return response;
  } catch {
    // private browsing, storage full: the checker still runs, uncached
    return fetch(url);
  }
}
