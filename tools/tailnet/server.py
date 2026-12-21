"""Read-only loopback backend for a caller-owned private shelf snapshot."""

import io
import os
import re
import socketserver
import stat
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

_LABEL = r"[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?"
_HOST = re.compile(rf"{_LABEL}\.{_LABEL}\.ts\.net")
_ROUTE = re.compile(r"(?:/[A-Za-z0-9_-][A-Za-z0-9._-]*)+")
_TYPES = {
    ".html": "text/html; charset=utf-8",
    ".css": "text/css; charset=utf-8",
    ".js": "text/javascript; charset=utf-8",
    ".mjs": "text/javascript; charset=utf-8",
    ".wasm": "application/wasm",
    ".svg": "image/svg+xml",
    ".txt": "text/plain; charset=utf-8",
    ".xml": "application/xml; charset=utf-8",
    ".json": "application/json",
    ".epub": "application/epub+zip",
}
_MAX_HEADERS = 32 * 1024
_CHUNK = 64 * 1024


def _opener(path, flags):
    # Don't follow a replaced leaf or block on a substituted pipe.
    return os.open(path, flags | getattr(os, "O_NOFOLLOW", 0) | getattr(os, "O_NONBLOCK", 0))


def _identity(info):
    if not stat.S_ISREG(info.st_mode) or info.st_nlink != 1 or info.st_size > 64 * 1024 * 1024:
        raise ValueError("invalid snapshot file")
    return info.st_dev, info.st_ino, info.st_size, info.st_mtime_ns, info.st_ctime_ns


def _snapshot(files):
    if not isinstance(files, dict) or not 1 <= len(files) <= 128:
        raise ValueError("invalid snapshot size")
    routes = {}
    for route, path in files.items():
        if (not isinstance(route, str) or len(route) > 1024
                or (route != "/" and not _ROUTE.fullmatch(route))):
            raise ValueError("invalid snapshot route")
        if (not isinstance(path, Path) or not path.is_absolute()
                or ".." in path.parts or path.parent.is_symlink()):
            raise ValueError("invalid snapshot path")
        identity = _identity(path.lstat())
        with open(path, "rb", opener=_opener) as source:
            if _identity(os.fstat(source.fileno())) != identity:
                raise ValueError("snapshot changed during startup")
        suffix = ".html" if route == "/" else Path(route).suffix.lower()
        mime = _TYPES.get(suffix, "application/octet-stream")
        if route == "/opds.xml":
            mime = "application/atom+xml; charset=utf-8"
        routes[route] = (path, identity, mime)
    return routes


class _Handler(BaseHTTPRequestHandler):
    # HTTP/1.0 closes after a single request. Limit the whole header block
    # and its read time before passing it to the standard HTTP parser.
    default_request_version = "HTTP/1.0"

    def handle(self):
        self.request_version = self.default_request_version
        deadline = time.monotonic() + 5
        data = bytearray()
        while True:
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                return
            self.connection.settimeout(remaining)
            chunk = self.connection.recv(4096)
            if not chunk:
                return
            # Search only the new bytes and a possible split terminator.
            start = max(0, len(data) - 3)
            data.extend(chunk)
            end = data.find(b"\r\n\r\n", start)
            if 0 <= end <= _MAX_HEADERS - 4:
                break
            if len(data) > _MAX_HEADERS:
                self.send_error(431)
                return
        self.connection.settimeout(10)
        self.rfile.close()
        self.rfile = io.BytesIO(memoryview(data)[:end + 4])
        super().handle()

    def parse_request(self):
        if not super().parse_request():
            return False
        # BaseHTTPRequestHandler collapses leading slashes. Do not accept
        # normalized targets, HTTP/0.9 or whitespace aliases.
        line = f"{self.command} {self.path} {self.request_version}\r\n"
        if (self.request_version not in ("HTTP/1.0", "HTTP/1.1")
                or self.raw_requestline != line.encode("latin-1") or self.headers.defects):
            self.send_error(400)
            return False
        hosts = self.headers.get_all("Host", [])
        if len(hosts) != 1 or hosts[0].lower() not in self.server.hosts:
            self.send_error(403)
            return False
        if self.command not in ("GET", "HEAD"):
            self.send_error(405)
            return False
        return True

    def log_message(self, *args):
        pass

    def _headers(self, status, size=0, content_type=None):
        self.send_response_only(status)
        self.send_header("Connection", "close")
        self.send_header("Cache-Control", "no-store")
        self.send_header("X-Content-Type-Options", "nosniff")
        self.send_header("Cross-Origin-Resource-Policy", "same-origin")
        self.send_header("Referrer-Policy", "no-referrer")
        if status == 405:
            self.send_header("Allow", "GET, HEAD")
        if content_type:
            self.send_header("Content-Type", content_type)
        self.send_header("Content-Length", str(size))
        self.end_headers()

    def send_error(self, code, message=None, explain=None):
        # Parser diagnostics may contain the raw request line or credentials.
        self._headers(code)

    def do_GET(self):
        route = "/" if self.path == "/?sample=epub" else self.path
        entry = self.server.routes.get(route)
        if entry is None:
            self.send_error(404)
            return
        path, identity, content_type = entry
        try:
            source = open(path, "rb", buffering=0, opener=_opener)
        except OSError:
            self.send_error(404)
            return
        with source:
            try:
                info = os.fstat(source.fileno())
                if _identity(info) != identity:
                    self.send_error(404)
                    return
            except (OSError, ValueError):
                self.send_error(404)
                return
            self._headers(200, info.st_size, content_type)
            if self.command == "HEAD":
                return
            remaining = info.st_size
            deadline = time.monotonic() + 120
            while remaining:
                if time.monotonic() >= deadline:
                    return
                block = source.read(min(_CHUNK, remaining))
                if not block or _identity(os.fstat(source.fileno())) != identity:
                    return
                self.wfile.write(block)
                remaining -= len(block)

    do_HEAD = do_GET


class _Server(ThreadingHTTPServer):
    request_queue_size = 64
    daemon_threads = False

    def server_bind(self):
        # Avoid HTTPServer's reverse DNS lookup, even for loopback.
        socketserver.TCPServer.server_bind(self)
        self.server_name, self.server_port = self.server_address

    def process_request(self, request, address):
        if not self.slots.acquire(timeout=0.25):
            self.shutdown_request(request)
            return
        try:
            super().process_request(request, address)
        except BaseException:
            self.slots.release()
            raise

    def process_request_thread(self, request, address):
        try:
            super().process_request_thread(request, address)
        finally:
            self.slots.release()

    def handle_error(self, request, client_address):
        # Never print tracebacks or addresses from the request path.
        pass


def make_server(files: dict[str, Path], host: str, port: int) -> ThreadingHTTPServer:
    """Validate all routes before listening. The caller owns shutdown and cleanup."""
    if not isinstance(host, str) or not _HOST.fullmatch(host):
        raise ValueError("expected a canonical machine.tailnet.ts.net host")
    if type(port) is not int or not 0 <= port <= 65535:
        raise ValueError("invalid port")
    routes = _snapshot(files)
    server = _Server(("127.0.0.1", port), _Handler)
    server.routes = routes
    server.hosts = {host, host + ":443", f"127.0.0.1:{server.server_port}"}
    server.slots = threading.BoundedSemaphore(16)
    return server
