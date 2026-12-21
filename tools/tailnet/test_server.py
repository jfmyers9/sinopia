"""Exercise only disposable loopback listeners and synthetic snapshots."""

from concurrent.futures import ThreadPoolExecutor
from contextlib import contextmanager, redirect_stderr, redirect_stdout
from http.client import HTTPConnection
import io
import os
from pathlib import Path
import socket
from tempfile import TemporaryDirectory
from threading import Thread
import unittest
from unittest.mock import patch

from server import make_server

HOST = "books.example.ts.net"


@contextmanager
def running(files):
    with make_server(files, HOST, 0) as server:
        thread = Thread(target=server.serve_forever, args=(0.01,))
        thread.start()
        try:
            yield server.server_address
        finally:
            server.shutdown()
            thread.join()


def get(address, path, host=None, method="GET"):
    connection = HTTPConnection(*address, timeout=5)
    try:
        connection.request(method, path, headers={"Host": host} if host else {})
        with connection.getresponse() as response:
            return response.status, response.headers, response.read()
    finally:
        connection.close()


def raw(address, request):
    with socket.create_connection(address, timeout=5) as client:
        client.sendall(request)
        with client.makefile("rb") as stream:
            return stream.read()


class ServerTests(unittest.TestCase):
    def setUp(self):
        directory = TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)
        self.index = self.root / "index.html"
        self.index.write_bytes(b"test reader")
        self.files = {"/": self.index, "/index.html": self.index}

    def test_loopback_host_and_only_explicit_https_or_local_authority(self):
        with patch("socket.getfqdn", side_effect=AssertionError), running(self.files) as address:
            ip, port = address
            self.assertEqual(ip, "127.0.0.1")
            self.assertGreater(port, 0)
            for host in (HOST, HOST.upper(), HOST + ":443", f"127.0.0.1:{port}"):
                self.assertEqual(get(address, "/", host)[0], 200)
            for host in ("localhost", "127.0.0.1", f"localhost:{port}", HOST + ".",
                         HOST + ":80", HOST + ".invalid", HOST + "@invalid", "other.example.ts.net"):
                with self.subTest(host=host):
                    self.assertEqual(get(address, "/", host)[0], 403)
            for fields in ("", f"Host: {HOST}\r\nHost: {HOST}\r\n",
                           f"Host: invalid\r\nX-Forwarded-Host: {HOST}\r\n"):
                reply = raw(address, f"GET / HTTP/1.1\r\n{fields}\r\n".encode())
                self.assertIn(b" 403 ", reply.splitlines()[0])

    def test_browser_types_and_head_parity(self):
        types = {
            "/": "text/html", "/index.html": "text/html", "/reader.css": "text/css",
            "/reader.js": "text/javascript", "/shelf.mjs": "text/javascript",
            "/mark.svg": "image/svg+xml", "/sinopia_web_bg.wasm": "application/wasm",
            "/opds.xml": "application/atom+xml", "/shelf.json": "application/json",
            "/books/0001.epub": "application/epub+zip", "/font-license.txt": "text/plain",
        }
        for route in types:
            if route not in self.files:
                path = self.root / route[1:]
                path.parent.mkdir(exist_ok=True)
                path.write_bytes(route.encode() + b"\0\xff")
                self.files[route] = path
        with running(self.files) as address:
            for route, mime in types.items():
                with self.subTest(route=route):
                    status, headers, body = get(address, route)
                    self.assertEqual(status, 200)
                    self.assertEqual(body, self.files[route].read_bytes())
                    self.assertEqual(headers.get_content_type(), mime)
                    self.assertEqual(int(headers["Content-Length"]), len(body))
                    self.assertEqual(headers["Cache-Control"], "no-store")
                    self.assertEqual(headers["X-Content-Type-Options"], "nosniff")
                    self.assertEqual(headers["Cross-Origin-Resource-Policy"], "same-origin")
                    self.assertEqual(headers["Referrer-Policy"], "no-referrer")
                    for name in ("Location", "Server", "Set-Cookie", "ETag", "Last-Modified"):
                        self.assertNotIn(name, headers)
                    head = raw(address, f"HEAD {route} HTTP/1.1\r\nHost: {HOST}\r\n\r\n".encode())
                    response, payload = head.split(b"\r\n\r\n", 1)
                    self.assertEqual(payload, b"")
                    self.assertIn(b" 200 ", response)
                    self.assertIn(f"Content-Type: {headers['Content-Type']}".encode(), response)
                    self.assertIn(f"Content-Length: {len(body)}".encode(), response)
            self.assertEqual(get(address, "/?sample=epub")[2], b"test reader")
            self.assertEqual(get(address, "/?sample=epub", method="HEAD")[0], 200)

    def test_exact_routes_only_even_for_raw_request_targets(self):
        (self.root / "private.txt").write_bytes(b"not published")
        with running(self.files) as address:
            self.files["/private.txt"] = self.root / "private.txt"
            del self.files["/"]
            self.assertEqual(get(address, "/")[2], b"test reader")
            for target in ("/private.txt", "/books/", "//", "//index.html", "/./index.html",
                           "/books/../index.html", "/%69ndex.html", "/%2e%2e/private.txt",
                           "/index.html/", "/index.html#fragment", "/index.html?sample=epub",
                           "/?sample=epub&more", "/?", "/?sample=txt", "/INDEX.html",
                           "/%2Findex.html", "/\\index.html", f"https://{HOST}/"):
                with self.subTest(target=target):
                    request = f"GET {target} HTTP/1.1\r\nHost: {HOST}\r\n\r\n"
                    response = raw(address, request.encode())
                    self.assertIn(response.split()[1], (b"400", b"404"))
                    self.assertNotIn(b"Location:", response)
                    self.assertTrue(response.endswith(b"\r\n\r\n"))
        with running({"/index.html": self.index}) as address:
            self.assertEqual(get(address, "/?sample=epub")[0], 404)

    def test_methods_and_errors_do_not_reflect_or_log_requests(self):
        output = io.StringIO()
        with redirect_stdout(output), redirect_stderr(output), running(self.files) as address:
            headers = (f"Host: {HOST}\r\nAuthorization: Bearer fixture-secret\r\n"
                       "Cookie: fixture-cookie\r\nOrigin: https://other.invalid\r\n\r\n")
            for method in ("POST", "PUT", "DELETE", "PATCH", "OPTIONS", "CONNECT", "TRACE"):
                reply = raw(address, f"{method} / HTTP/1.1\r\n{headers}".encode())
                self.assertIn(b" 405 ", reply.splitlines()[0])
                self.assertIn(b"Allow: GET, HEAD", reply)
            for line in ("GET / HTTP/1.1", "GET /?fixture-secret HTTP/1.1",
                         "GET / HTTP/fixture-secret", "fixture-secret / HTTP/1.1",
                         "GET / extra fixture-secret HTTP/1.1", "HEAD /missing HTTP/1.1"):
                reply = raw(address, f"{line}\r\n{headers}".encode())
                self.assertNotIn(b"fixture-", reply)
                self.assertNotIn(b"access-control-", reply.lower())
                self.assertIn(b"Cache-Control: no-store", reply)
        self.assertEqual(output.getvalue(), "")
        self.assertEqual(self.index.read_bytes(), b"test reader")

    def test_header_limit_includes_the_terminator(self):
        prefix = f"GET / HTTP/1.1\r\nHost: {HOST}\r\nX-Test: ".encode()
        with running(self.files) as address:
            for length, status in [(32768, b"200"), (32769, b"431")]:
                request = prefix.ljust(length - 4, b"x") + b"\r\n\r\n"
                self.assertEqual(raw(address, request).split()[1], status)

    def test_startup_rejects_bad_input_before_binding(self):
        with patch("socketserver.TCPServer.server_bind", side_effect=AssertionError):
            for host in ("", "localhost", "0.0.0.0", "example.ts.net", HOST + ".invalid",
                         "https://" + HOST, HOST + ":80", "a..ts.net", "-bad.example.ts.net",
                         "a.b.c.ts.net", "a" * 64 + ".example.ts.net", HOST + "\n"):
                with self.assertRaises(ValueError):
                    make_server(self.files, host, 0)
            for port in (-1, 65536, True, "80"):
                with self.assertRaises(ValueError):
                    make_server(self.files, HOST, port)
            for route in ("", "relative", "//x", "/./x", "/a/../x", "/x\\y",
                          "/%2f", "/x?", "/x#a", "/x\r\n"):
                with self.assertRaises(ValueError):
                    make_server({route: self.index}, HOST, 0)
            for path in (self.root, self.root / "absent", Path("index.html"), str(self.index)):
                with self.assertRaises((ValueError, OSError)):
                    make_server({"/": path}, HOST, 0)
            with self.assertRaises(ValueError):
                make_server({f"/{i}": self.index for i in range(129)}, HOST, 0)
            with self.index.open("wb") as file:
                file.truncate(64 * 1024 * 1024 + 1)
            with self.assertRaises(ValueError):
                make_server(self.files, HOST, 0)

    def test_only_original_regular_files_are_served(self):
        private = self.root / "other"
        private.write_bytes(b"not public!")
        link = self.root / "linked"
        link.symlink_to(private)
        with self.assertRaises(ValueError):
            make_server({"/": link}, HOST, 0)
        with running(self.files) as address:
            self.index.unlink()
            self.assertEqual(get(address, "/")[0], 404)
            self.index.symlink_to(private)
            self.assertEqual(get(address, "/")[0], 404)
            self.index.unlink()
            private.replace(self.index)
            self.assertEqual(get(address, "/", method="HEAD")[0], 404)
            self.assertEqual(get(address, "/")[0], 404)
        with running(self.files) as address:
            self.index.write_bytes(b"new content")
            os.utime(self.index, (1, 1))
            self.assertEqual(get(address, "/")[0], 404)
        link.unlink()
        os.link(self.index, link)
        with self.assertRaises(ValueError):
            make_server(self.files, HOST, 0)

    def test_parallel_modules_and_bounded_book_reads(self):
        path = self.root / "book.epub"
        body = bytes(range(256)) * 4097
        path.write_bytes(body)
        self.files["/books/0001.epub"] = path
        for i in range(20):
            self.files[f"/mod{i}.mjs"] = self.index
        with running(self.files) as address, socket.create_connection(address, timeout=5):
            with ThreadPoolExecutor(max_workers=10) as pool:
                replies = pool.map(lambda i: get(address, f"/mod{i}.mjs")[2], range(20))
                self.assertEqual(list(replies), [b"test reader"] * 20)
            reads = []

            class Instrumented(io.FileIO):
                def read(self, size=-1):
                    reads.append(size)
                    return super().read(size)

            with patch("server.open", create=True, side_effect=lambda *a, **kw: Instrumented(path)):
                self.assertEqual(get(address, "/books/0001.epub")[2], body)
            self.assertGreater(len(reads), 1)
            self.assertTrue(all(0 < n <= 65536 for n in reads))


if __name__ == "__main__":
    unittest.main()
