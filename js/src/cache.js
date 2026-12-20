// Checkers stay in the browser: kept in its Cache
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

// Read, change and write the dates in one go, with no await between: files
// fetched at the same time would otherwise each write back a copy without
// the others' dates.
function updateUsed(change) {
  const used = lastUsed();
  change(used);
  localStorage.setItem(USED, JSON.stringify(used));
}

/**
 * The checker's file, from the cache when it is there, else downloaded
 * and kept. Hand it to WebAssembly.compileStreaming.
 * @param {string} name the file's name without its hash: a checker ("iecf", "micropython", "c") or another file ("build/cc")
 * @param {string} url its file, named `<name>-<hash>.wasm`
 */
export async function cachedResponse(name, url) {
  url = new URL(url, globalThis.location?.href).href;
  if (typeof caches === "undefined") return fetch(url);
  try {
    const cache = await caches.open(CACHE);
    const now = Date.now();
    // A file kept without a date (kept before dates were) counts as used now.
    const keys = await cache.keys();
    // Another version of this file: the same name, then a content hash
    // ("iecf" is not "iecf-cli"; a name may have a directory, "build/cc").
    const version = new RegExp(`/${name.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")}-[0-9a-f]+\\.\\w+$`);
    const gone = [];
    updateUsed((used) => {
      used[url] = now;
      for (const request of keys) {
        used[request.url] ??= now;
        const old = request.url !== url && version.test(new URL(request.url).pathname);
        const stale = now - used[request.url] > UNUSED_DAYS * 864e5;
        if (old || stale) {
          gone.push(request);
          delete used[request.url];
        }
      }
    });
    for (const request of gone) await cache.delete(request);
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
