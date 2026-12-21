#!/usr/bin/env python3
"""Serve the built reader over loopback."""
import argparse
from functools import partial
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer


class TestServer(ThreadingHTTPServer):
    # Concurrent module and stylesheet requests can exhaust the default backlog of five.
    request_queue_size = 128


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--directory", default="target/web")
    parser.add_argument("--port", type=int, default=8045)
    args = parser.parse_args()
    handler = partial(SimpleHTTPRequestHandler, directory=args.directory)
    with TestServer(("127.0.0.1", args.port), handler) as server:
        print(f"Serving Sinopia at http://127.0.0.1:{server.server_port}/", flush=True)
        server.serve_forever()
