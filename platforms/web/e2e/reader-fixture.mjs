import { fileURLToPath } from 'node:url';

export async function serveReader(page, origin, handle) {
  // Intercept every request, even the app itself, so no DNS, TLS server or
  // external service is needed. All account inputs below are fixtures.
  await page.route('**/*', async route => {
    const req = route.request();
    const url = new URL(req.url());
    if (url.origin === origin && /^\/[\w.-]*$/.test(url.pathname) && !url.pathname.includes('..')) {
      const file = url.pathname === '/' ? 'index.html' : url.pathname.slice(1);
      return route.fulfill({ path: fileURLToPath(new URL('../../../target/web/' + file, import.meta.url)) });
    }
    return handle(route, url, req);
  });
}
