// IP-based HTTP pages still have getRandomValues, but randomUUID, SubtleCrypto
// and Web Locks are restricted to secure contexts in current browsers.
export function randomUUID(): string {
  if (typeof crypto.randomUUID === "function") return crypto.randomUUID();
  const bytes = crypto.getRandomValues(new Uint8Array(16));
  bytes[6] = (bytes[6] & 15) | 64;
  bytes[8] = (bytes[8] & 63) | 128;
  const id = hex(bytes);
  return [id.slice(0, 8), id.slice(8, 12), id.slice(12, 16), id.slice(16, 20), id.slice(20)].join("-");
}

function hex(bytes: Uint8Array): string {
  return Array.from(bytes, (value) => value.toString(16).padStart(2, "0")).join("");
}

export async function sha256Hex(bytes: Uint8Array<ArrayBuffer>): Promise<string> {
  if (crypto.subtle) return hex(new Uint8Array(await crypto.subtle.digest("SHA-256", bytes)));
  const { sha256 } = await import("@noble/hashes/sha2.js");
  return hex(sha256(bytes));
}

// Use IndexedDB's serializable read/write transaction to arbitrate tabs.
// Never keep a database transaction open across a network operation. A lease
// also lets a later tab resume a playback branch after a browser crash.
const lifetime = 60000;
let connection: Promise<IDBDatabase> | undefined;
function database() {
  return (connection ??= new Promise<IDBDatabase>((resolve, reject) => {
    const open = indexedDB.open("audnext-tab-locks", 1);
    open.onupgradeneeded = () => open.result.createObjectStore("locks");
    open.onerror = () => reject(open.error);
    open.onsuccess = () => {
      const db = open.result;
      db.onversionchange = () => db.close();
      db.onclose = () => (connection = undefined);
      resolve(db);
    };
  }));
}

async function changeLease(key: string, owner: string, action: "claim" | "renew" | "release") {
  const db = await database();
  return new Promise<boolean>((resolve, reject) => {
    const tx = db.transaction("locks", "readwrite");
    const store = tx.objectStore("locks");
    const read = store.get(key);
    let changed = false;
    read.onsuccess = () => {
      const current = read.result;
      if (action === "claim" ? current?.expires > Date.now() : current?.owner !== owner) return;
      if (action === "release") store.delete(key);
      else store.put({ owner, expires: Date.now() + lifetime }, key);
      changed = true;
    };
    tx.oncomplete = () => resolve(changed);
    tx.onabort = () => reject(tx.error ?? new Error("无法访问浏览器存储"));
  });
}

async function lease<T>(key: string, wait: boolean, work: (held: boolean) => Promise<T>): Promise<T> {
  const owner = randomUUID();
  while (!(await changeLease(key, owner, "claim"))) {
    if (!wait) return work(false);
    await new Promise((resolve) => setTimeout(resolve, 100));
  }
  const timer = setInterval(() => void changeLease(key, owner, "renew").catch(() => {}), lifetime / 4);
  try {
    return await work(true);
  } finally {
    clearInterval(timer);
    await changeLease(key, owner, "release").catch(() => {});
  }
}

export async function withLock<T>(key: string, work: () => Promise<T>): Promise<T> {
  if (navigator.locks?.request) return await navigator.locks.request(key, work);
  return lease(key, true, work);
}

export function tryLock(key: string, work: (held: boolean) => Promise<void> | void) {
  if (navigator.locks?.request)
    return navigator.locks.request(key, { ifAvailable: true }, (lock) => work(!!lock));
  return lease(key, false, async (held) => work(held));
}
