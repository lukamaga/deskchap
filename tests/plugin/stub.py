#!/usr/bin/env python3
"""Stand-in for the Tamagent app. Logs every request as one JSON line.

Usage: stub.py PORTFILE LOGFILE STATEDIR

Listens on a free loopback port. When ready, writes "PORT DEADPORT HANGPORT"
to PORTFILE:
  DEADPORT  nothing is bound there, so a connection is refused at once, as
            when the app is not running. (A socket that is bound but does not
            listen is not enough: macOS drops the SYN and the connect hangs.)
  HANGPORT  listens but never accepts, so a request hangs until the client
            gives up.

/health answers 200 only while STATEDIR/health_on exists, 503 otherwise.
Every POST answers 204.
"""
import json
import os
import socket
import sys
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

port_file, log_path, state_dir = sys.argv[1:4]


class Handler(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def _log(self, body):
        entry = {
            "method": self.command,
            "path": self.path,
            "content_type": self.headers.get("Content-Type"),
            "origin": self.headers.get("Origin"),
            "token": self.headers.get("X-Tamagent-Token"),
            "body": body.decode("utf-8", "replace"),
        }
        try:
            entry["json"] = json.loads(body) if body else None
            entry["valid_json"] = True
        except ValueError:
            entry["valid_json"] = False
        with open(log_path, "a") as f:
            f.write(json.dumps(entry) + "\n")

    def do_GET(self):
        self._log(b"")
        if self.path == "/health" and os.path.exists(os.path.join(state_dir, "health_on")):
            data = b'{"name":"tamagent","version":"0.1.0"}'
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(data)))
            self.end_headers()
            self.wfile.write(data)
        else:
            self.send_response(503)
            self.send_header("Content-Length", "0")
            self.end_headers()

    def do_POST(self):
        n = int(self.headers.get("Content-Length") or 0)
        body = self.rfile.read(n) if n else b""
        self._log(body)
        self.send_response(204)
        self.end_headers()


def refused_port():
    """A free port that refuses connections now. Another process could bind it
    later, but the window is short and the tests only post {} to it."""
    for _ in range(20):
        probe = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
        probe.bind(("127.0.0.1", 0))
        port = probe.getsockname()[1]
        probe.close()
        test = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
        test.settimeout(0.3)
        try:
            test.connect(("127.0.0.1", port))
        except ConnectionRefusedError:
            return port
        except OSError:
            pass
        finally:
            test.close()
    sys.exit("stub.py: found no refused port")


server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
hang = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
hang.bind(("127.0.0.1", 0))
hang.listen(64)
dead_port = refused_port()

tmp = port_file + ".tmp"
with open(tmp, "w") as f:
    f.write("%d %d %d\n" % (server.server_address[1], dead_port, hang.getsockname()[1]))
os.replace(tmp, port_file)

server.serve_forever()
