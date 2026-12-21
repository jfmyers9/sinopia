"""Serve the built reader to the local Playwright browsers."""
from functools import partial
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer


class TestServer(ThreadingHTTPServer):
    # Concurrent module and stylesheet requests can exhaust the default backlog of five.
    request_queue_size = 128


if __name__ == "__main__":
    handler = partial(SimpleHTTPRequestHandler, directory="target/web")
    with TestServer(("127.0.0.1", 8045), handler) as server:
        server.serve_forever()
