// build.sh supplies the fixed public asset list and its build revision.
const scope = self.registration.scope;
const prefix = 'sinopia:reader:' + scope + ':';
const cacheName = prefix + revision;
const urls = new Set(assets.map(path => new URL(path, scope).href));

self.addEventListener('install', event => {
  // addAll publishes the complete batch or none of it. A failed update
  // leaves the active worker and its previous build usable.
  event.waitUntil(caches.open(cacheName).then(cache => cache.addAll(
    [...urls].map(url => new Request(url, {
      mode: 'same-origin', credentials: 'omit', redirect: 'error',
      referrerPolicy: 'no-referrer', cache: 'reload',
    })),
  )));
});

self.addEventListener('activate', event => {
  event.waitUntil(caches.keys().then(keys => Promise.all(
    keys.filter(key => key.startsWith(prefix) && key !== cacheName).map(key => caches.delete(key)),
  )));
});

self.addEventListener('fetch', event => {
  const request = event.request;
  if (request.method !== 'GET' || request.headers.has('authorization') || request.headers.has('range')) return;
  let url = request.url;
  if (request.mode === 'navigate') {
    const index = new URL('index.html', scope).href;
    if (![scope, index, scope + '?sample=epub', index + '?sample=epub'].includes(url)) return;
    url = index;
  }
  // Leave catalog, sync, user files and other applications alone.
  if (!urls.has(url)) return;
  event.respondWith(caches.match(url, { cacheName })
    .catch(() => undefined).then(response => response || fetch(request)));
});
