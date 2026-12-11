// One-way migration for profiles that have the old offline player installed.
// The build records the asset manifest path below for the release verifier.
// Web assets: WEB_ASSET_MANIFEST
self.addEventListener("install", event => event.waitUntil(self.skipWaiting()));

self.addEventListener("activate", event => event.waitUntil((async () => {
  // Match before claim so public preview tabs already on the network do not reload.
  const tabs = await self.clients.matchAll({ type: "window" });
  await self.clients.claim();
  await self.registration.unregister();
  const cleanup = caches.keys().then(names =>
    Promise.allSettled(names.filter(name => name.startsWith("audiobook-shell:")).map(name => caches.delete(name))));
  const reload = tabs.map(tab => tab.navigate(tab.url));
  // Older database connections close on versionchange. A blocked deletion
  // continues when the old document goes away.
  const database = new Promise((resolve, reject) => {
    const request = indexedDB.deleteDatabase("audiobook-offline");
    request.onsuccess = request.onblocked = resolve;
    request.onerror = reject;
  });
  await Promise.allSettled([cleanup, database, ...reload]);
})()));
