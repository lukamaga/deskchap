"""Starts a built Tamagent binary and checks it end to end.

Usage: python tests/app/smoke.py <path to Tamagent or Tamagent.exe>

It runs the app on a free port with an empty session registry, adds one fake
live session for this Python process, posts hook events like the plugin does
and checks /state after each step. Only the standard library is used, so it
runs the same on the macOS and Windows CI runners.

Quit a running Tamagent first when you run this on your own machine: a second
copy only tells the running one to show the pet, then exits. On macOS and
Linux the app gets a temporary HOME, so your settings and token stay as they
are. On Windows the app finds the home folder through the system, not HOME.
"""

import json
import os
import socket
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.request
from pathlib import Path

TIMEOUT = 60  # seconds for the first /health, the app may compile shaders or start WebView2


def free_port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def request(base, method, path, body=None, headers=None):
    data = json.dumps(body).encode() if body is not None else None
    req = urllib.request.Request(base + path, data=data, method=method, headers=headers or {})
    if data is not None:
        req.add_header("Content-Type", "application/json")
    try:
        with urllib.request.urlopen(req, timeout=5) as r:
            text = r.read().decode()
            return r.status, json.loads(text) if text else None
    except urllib.error.HTTPError as e:
        return e.code, None
    except (urllib.error.URLError, ConnectionError, TimeoutError):
        return 0, None  # not listening yet


def wait_for(what, check, seconds=10):
    end = time.time() + seconds
    last = None
    while time.time() < end:
        last = check()
        if last:
            return last
        time.sleep(0.25)
    raise AssertionError(f"timed out waiting for {what}")


def main():
    if len(sys.argv) != 2:
        sys.exit(__doc__)
    binary = Path(sys.argv[1]).resolve()
    if not binary.exists():
        sys.exit(f"no binary at {binary}")

    port = free_port()
    base = f"http://127.0.0.1:{port}"
    config_dir = Path(tempfile.mkdtemp(prefix="tamagent-smoke-"))
    sessions = config_dir / "sessions"
    sessions.mkdir()
    started = int(time.time() * 1000)

    def write_registry(status):
        """A live interactive session owned by this process."""
        now = int(time.time() * 1000)
        (sessions / f"{os.getpid()}.json").write_text(
            json.dumps(
                {
                    "pid": os.getpid(),
                    "sessionId": "smoke-registry",
                    "cwd": str(config_dir / "my-app"),
                    "kind": "interactive",
                    "entrypoint": "cli",
                    "name": "smoke session",
                    "status": status,
                    "startedAt": started - 1000,
                    "updatedAt": now,
                    "statusUpdatedAt": now,
                }
            )
        )

    write_registry("busy")

    env = dict(os.environ, TAMAGENT_PORT=str(port), CLAUDE_CONFIG_DIR=str(config_dir))
    home = Path.home()
    if os.name != "nt":
        home = config_dir / "home"
        home.mkdir()
        env["HOME"] = str(home)
    log = open(config_dir / "app.log", "w")
    app = subprocess.Popen([str(binary)], env=env, stdout=log, stderr=subprocess.STDOUT)
    ok = False
    try:
        health = wait_for(
            "/health",
            lambda: request(base, "GET", "/health")[1] if app.poll() is None else sys.exit("the app exited"),
            TIMEOUT,
        )
        assert health["name"] == "tamagent", health
        print(f"ok   /health answers, version {health['version']}")

        token_file = home / ".tamagent" / "hook-header"
        line = wait_for("the token file", lambda: token_file.exists() and token_file.read_text().strip())
        name, _, value = line.partition(":")
        assert name.strip() == "X-Tamagent-Token" and len(value.strip()) == 64, "unexpected token file"
        auth = {"X-Tamagent-Token": value.strip()}
        key = (home / ".tamagent" / "outbox-key").read_text().strip()
        assert len(key) == 64 and key != value.strip(), "unexpected outbox key file"
        if os.name != "nt":
            for f in ("hook-header", "outbox-key"):
                assert (home / ".tamagent" / f).stat().st_mode & 0o777 == 0o600, f"{f} is not 0600"
        print("ok   token and outbox key files written")

        assert request(base, "GET", "/state")[0] == 401
        assert request(base, "GET", "/state", headers={**auth, "Origin": "https://example.com"})[0] == 403
        print("ok   /state refuses a missing token (401) and a browser Origin (403)")

        def state():
            return request(base, "GET", "/state", headers=auth)[1]

        s = wait_for("the registry session", lambda: (lambda d: d if d and d["sessions"] else None)(state()))
        assert s["petId"] == "tama", f"pet {s['petId']}"
        print(f"ok   pet {s['petId']} loaded, registry session seen: {s['sessions'][0].get('label')}")
        wait_for("running from the busy registry session", lambda: state()["pet"]["state"] == "running")
        print("ok   busy session shows running")

        def hook(event, extra=None):
            body = {"hook_event_name": event, "session_id": "smoke-hook", "cwd": str(config_dir / "api")}
            body.update(extra or {})
            code, _ = request(base, "POST", "/hook", body, auth)
            assert code == 204, f"/hook {event} returned {code}"

        hook("SessionStart")
        hook("UserPromptSubmit")
        hook("PermissionRequest")
        s = wait_for("waiting after PermissionRequest", lambda: (lambda d: d if d["pet"]["state"] == "waiting" else None)(state()))
        print(f"ok   PermissionRequest shows waiting, bubble: {s['pet']['bubble']}")
        hook("Stop")
        wait_for("running again after Stop", lambda: state()["pet"]["state"] == "running")
        print("ok   Stop clears waiting")

        assert request(base, "GET", "/outbox?session=smoke-registry")[0] == 401
        code, body = request(base, "GET", "/outbox?session=smoke-registry", headers=auth)
        assert code == 200 and body == {"key": key, "messages": []}, (code, body)
        assert request(base, "GET", "/outbox?session=no%20such", headers=auth)[0] == 400
        assert request(base, "POST", "/outbox?session=smoke-registry", {"text": "hi"}, auth)[0] == 405
        print("ok   /outbox answers the key and an empty list, refuses a missing token (401), a bad id (400) and POST (405)")

        assert request(base, "POST", "/config", {"size": 100}, auth)[0] == 204
        wait_for("size 100 from /config", lambda: state()["settings"]["size"] == 100)
        print("ok   /config sets the size")

        code, body = request(base, "GET", "/outbox?session=smoke-hook&activity=123&tool=1&limit_reset=x", headers=auth)
        assert code == 200 and body["messages"] == [], (code, body)
        print("ok   /outbox takes the mod's activity report and ignores a bad value")

        # The watchdog: a server error names its reason once nothing is busy.
        write_registry("idle")
        wait_for("the registry session idle", lambda: state()["pet"]["state"] != "running")
        hook("StopFailure", {"error": "server_error"})
        s = wait_for("the Server error bubble", lambda: (lambda d: d if d["pet"]["state"] == "failed" else None)(state()))
        assert s["pet"]["bubble"] == "Server error \u00b7 api", s["pet"]
        failed = next(x for x in s["sessions"] if x["sessionId"] == "smoke-hook")
        assert failed["error"] == "server_error" and failed["agent"] == "claude", failed
        print(f"ok   StopFailure with server_error shows: {s['pet']['bubble']}")

        # A Codex session, known only from its hooks.
        codex = {"session_id": "smoke-codex", "cwd": str(config_dir / "web"), "agent": "codex"}
        assert request(base, "POST", "/hook", {"hook_event_name": "SessionStart", **codex}, auth)[0] == 204
        assert request(base, "POST", "/hook", {"hook_event_name": "PermissionRequest", **codex}, auth)[0] == 204
        s = wait_for("the Codex session", lambda: (lambda d: d if d["pet"]["state"] == "waiting" else None)(state()))
        found = next(x for x in s["sessions"] if x["sessionId"] == "smoke-codex")
        assert found["agent"] == "codex" and found["label"] == "web (Codex)" and not found["inRegistry"], found
        assert s["pet"]["bubble"] == "Needs you \u00b7 web (Codex) +1", s["pet"]
        print(f"ok   Codex events add a Codex session: {s['pet']['bubble']}")
        ok = True
    finally:
        app.terminate()
        try:
            app.wait(10)
        except subprocess.TimeoutExpired:
            app.kill()
        log.close()
        if not ok:
            print("---- app output ----")
            print((config_dir / "app.log").read_text(errors="replace"))
    print("smoke test passed")


if __name__ == "__main__":
    main()
