"""Loopback CONNECT and TLS peer for the native reader test. No upstream socket."""
import json
from pathlib import Path
import socketserver
import ssl
import subprocess
import sys
from tempfile import TemporaryDirectory

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "tests/conformance"))
from bookorbit import BASIC, BOOK, CATALOG, DIGEST, REMOTE, Service


class BookOrbit(Service):
    def handle_request(self):
        if self.path.startswith(CATALOG):
            assert self.headers.get("Authorization") == BASIC
            assert not self.headers.get("X-Auth-User") and not self.headers.get("X-Auth-Key")
            if self.path == CATALOG + "/download":
                return self.respond(BOOK.read_bytes(), "application/epub+zip")
            if self.path == CATALOG + "/redirect":
                self.send_response(302)
                self.send_header("Location", CATALOG)
                self.end_headers()
                return
            assert self.path == CATALOG
            return self.respond(b'''<feed xmlns="http://www.w3.org/2005/Atom">
              <entry><title>The Tide Clock</title>
                <link type="application/epub+zip" rel="http://opds-spec.org/acquisition"
                       href="/api/v1/opds/download"/></entry></feed>''', "application/atom+xml")
        super().handle_request()

    def respond(self, data, *args, **kwargs):
        if self.command == "PUT" and self.server.sent:
            self.server.remote["timestamp"] = json.loads(data)["timestamp"]
        super().respond(data, *args, **kwargs)

    do_GET = do_PUT = handle_request


class Proxy(socketserver.StreamRequestHandler):
    rbufsize = 0

    def handle(self):
        self.connection.settimeout(8)
        head = self.rfile.readline(4096)
        assert head.startswith(b"CONNECT books.fixture.ts.net:443 "), head.split(b" ")[0]
        while True:
            line = self.rfile.readline(4096)
            assert line and not line.lower().startswith((b"authorization:", b"x-auth-"))
            if line == b"\r\n":
                break
        self.wfile.write(b"HTTP/1.1 200 Connection established\r\n\r\n")
        with context.wrap_socket(self.connection, server_side=True) as tls:
            BookOrbit(tls, self.client_address, self.server)


if __name__ == "__main__":
    with TemporaryDirectory() as tmp, socketserver.TCPServer(("127.0.0.1", 0), Proxy) as peer:
        root = Path(tmp)
        (root / "config").write_text("""[req]
    distinguished_name = dn
    x509_extensions = leaf
    prompt = no
    [dn]
    CN = books.fixture.ts.net
    [leaf]
    basicConstraints = critical, CA:FALSE
    subjectAltName = DNS:books.fixture.ts.net
    """)
        subprocess.run(["openssl", "req", "-x509", "-newkey", "rsa:2048", "-nodes",
                        "-config", "config", "-days", "1", "-keyout", "key", "-out", "cert"],
                       cwd=root, check=True, stderr=subprocess.PIPE)
        context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        context.load_cert_chain(root / "cert", root / "key")
        peer.credentials, peer.calls, peer.bad_auth, peer.stale = [], [], False, False
        peer.sent = None
        peer.remote = dict(document=DIGEST, progress=REMOTE, percentage=0.01, timestamp=100)
        print(peer.server_address[1], root, flush=True)
        peer.timeout = 10
        while sys.stdin.buffer.read(1):
            peer.handle_request()
