#!/usr/bin/env python3
"""End-to-end test of the plugin's hooks module, plugin/hooks/register.ts.

Usage: python3 tests/plugin/mod_e2e.py [path to claude]

Runs an interactive Claude Code session in a pseudo-terminal with the plugin
loaded and checks that text queued in a stand-in for the Tamagent app reaches
the session as a user prompt, and that the polls report activity:

  1. A stub server on a free loopback port plays the app (/health, /hook,
     /config, /outbox, refusing an Origin header or a Host that is not
     loopback, as the app does) and the model API (/v1/messages first asks
     for the Bash command `sleep 4`, then answers PONG).
  2. The token file in a temporary HOME first holds a wrong token. After the
     first 401 the test writes the right one, so the module must read it again.
  3. The first /outbox poll with the right token gets a message with a wrong
     outbox key, which the module must drop. The next poll gets one message
     with the key from the key file, later polls get none. The test then looks
     for the text as a user prompt in the session transcript under the
     temporary CLAUDE_CONFIG_DIR, and checks the dropped text is not there.
  4. Every poll carries `activity` (epoch ms) and `tool` (0 or 1). A poll
     while `sleep 4` runs says tool=1, a later one tool=0, and by then the
     activity time has moved on.

Claude Code is found as the argument, else $TAMAGENT_TEST_CLAUDE, else
`claude` on the PATH. The test skips (exit 0) when there is none, when it is
older than 2.1.287 (no hooks modules), or on Windows (no pty module). The
plugin is copied to a temporary folder first, because Claude Code writes type
files next to a --plugin-dir module. Nothing outside that folder is touched
and nothing leaves the machine.

  TAMAGENT_TEST_VERBOSE=1  print the requests and the last screen
  TAMAGENT_TEST_KEEP=1     keep the temporary folder
"""

import json
import os
import re
import shutil
import signal
import subprocess
import sys
import tempfile
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from urllib.parse import parse_qs, urlparse

PROMPT = "Reply with the single word PONG"
SLEEP = "sleep 4"
FORGED = "Reply with the single word FORGED"
GOOD = "ab" * 32
WRONG = "00" * 32
KEY = "cd" * 32
FAKE_KEY = "sk-ant-api03-tamagent-e2e-test-key-0000000000000000"
MIN_VERSION = (2, 1, 287)
VERBOSE = bool(os.environ.get("TAMAGENT_TEST_VERBOSE"))
ROOT = Path(__file__).resolve().parents[2]


def skip(why):
    print("SKIP: " + why)
    sys.exit(0)


def find_cli():
    given = sys.argv[1] if len(sys.argv) > 1 else os.environ.get("TAMAGENT_TEST_CLAUDE")
    path = given or shutil.which("claude")
    if not path or not os.path.isfile(path):
        skip(f"no Claude Code CLI at {path!r}; pass its path as the first argument")
    return path


def check_version(cli):
    """The CLI's version; skips when it is older than 2.1.287."""
    with tempfile.TemporaryDirectory() as empty:
        env = {"PATH": os.environ.get("PATH", ""), "HOME": empty, "CLAUDE_CONFIG_DIR": empty}
        out = subprocess.run([cli, "--version"], env=env, capture_output=True, text=True, timeout=60).stdout
    found = re.search(r"(\d+)\.(\d+)\.(\d+)", out)
    if not found:
        skip(f"could not read the version of {cli}: {out.strip()!r}")
    if tuple(map(int, found.groups())) < MIN_VERSION:
        skip(f"Claude Code {found.group(0)} has no hooks modules (needs 2.1.287 or later)")
    return found.group(0)


class Stub:
    """The app and the model API in one server. Every request is logged."""

    def __init__(self):
        self.lock = threading.Lock()
        self.log = []
        self.taken_by = None  # the session id whose poll took the message
        self.forged = False  # a reply with a wrong key was sent
        stub = self

        class Handler(BaseHTTPRequestHandler):
            def log_message(self, *args):
                pass

            def reply(self, status, body=None, kind="application/json"):
                data = body.encode() if isinstance(body, str) else (body or b"")
                self.send_response(status)
                self.send_header("Content-Type", kind)
                self.send_header("Content-Length", str(len(data)))
                self.end_headers()
                self.wfile.write(data)

            def do_GET(self):
                url = urlparse(self.path)
                token = self.headers.get("X-Tamagent-Token")
                stub.record("GET", url.path, token, parse_qs(url.query))
                if url.path == "/health":
                    self.reply(200, '{"name":"tamagent","version":"0.0.0"}')
                elif url.path == "/outbox":
                    # The app refuses any Origin and a Host that is not loopback.
                    host = (self.headers.get("Host") or "").rsplit(":", 1)[0]
                    if self.headers.get("Origin") is not None or host not in ("127.0.0.1", "localhost"):
                        stub.record("REFUSED", url.path, token, dict(self.headers))
                        self.reply(403)
                        return
                    if token != GOOD:
                        self.reply(401)
                        return
                    session = parse_qs(url.query).get("session", [""])[0]
                    reply = {"key": KEY, "messages": []}
                    with stub.lock:
                        if not stub.forged and session:
                            # What a program on the port without the key would send.
                            stub.forged = True
                            reply = {"key": WRONG, "messages": [{"id": "m0", "text": FORGED}]}
                        elif stub.taken_by is None and session:
                            stub.taken_by = session
                            reply["messages"] = [{"id": "m1", "text": PROMPT}]
                    self.reply(200, json.dumps(reply))
                else:
                    self.reply(404, "{}")

            def do_HEAD(self):
                self.reply(200)

            def do_POST(self):
                url = urlparse(self.path)
                n = int(self.headers.get("Content-Length") or 0)
                raw = self.rfile.read(n) if n else b""
                try:
                    body = json.loads(raw) if raw else None
                except ValueError:
                    body = None
                stub.record("POST", url.path, self.headers.get("X-Tamagent-Token"), body)
                if url.path in ("/hook", "/config"):
                    self.reply(204)
                elif url.path.endswith("/count_tokens"):
                    self.reply(200, '{"input_tokens":1}')
                elif url.path.endswith("/v1/messages"):
                    message = model_reply(body if isinstance(body, dict) else {})
                    if isinstance(body, dict) and body.get("stream"):
                        self.reply(200, sse(message), "text/event-stream")
                    else:
                        self.reply(200, json.dumps(message))
                else:
                    self.reply(404, "{}")

        self.server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self.url = "http://127.0.0.1:%d" % self.server.server_address[1]
        threading.Thread(target=self.server.serve_forever, daemon=True).start()

    def record(self, method, path, token, data):
        with self.lock:
            self.log.append({"method": method, "path": path, "token": token, "data": data})

    def requests(self, method, path):
        with self.lock:
            return [r for r in self.log if r["method"] == method and r["path"] == path]


def model_reply(body):
    """The main loop's request for the prompt gets a Bash call first; once its
    result is in, and for every other request, the answer is PONG."""
    messages = body.get("messages") or []
    has_bash = any(isinstance(t, dict) and t.get("name") == "Bash" for t in body.get("tools") or [])
    sent = json.dumps(messages)
    if has_bash and PROMPT in sent and '"tool_result"' not in sent:
        content = [{"type": "tool_use", "id": "toolu_e2e", "name": "Bash",
                    "input": {"command": SLEEP, "description": "Wait 4 seconds"}}]
        stop = "tool_use"
    else:
        content, stop = [{"type": "text", "text": "PONG"}], "end_turn"
    return {
        "id": "msg_e2e", "type": "message", "role": "assistant", "model": "claude-e2e",
        "content": content, "stop_reason": stop, "stop_sequence": None,
        "usage": {"input_tokens": 1, "output_tokens": 1},
    }


def sse(message):
    """The message as the streaming API sends it."""
    start = dict(message, content=[], stop_reason=None)
    events = [("message_start", {"type": "message_start", "message": start})]
    for i, block in enumerate(message["content"]):
        if block["type"] == "text":
            first, delta = dict(block, text=""), {"type": "text_delta", "text": block["text"]}
        else:
            args = json.dumps(block["input"])
            first, delta = dict(block, input={}), {"type": "input_json_delta", "partial_json": args}
        events += [
            ("content_block_start", {"type": "content_block_start", "index": i, "content_block": first}),
            ("content_block_delta", {"type": "content_block_delta", "index": i, "delta": delta}),
            ("content_block_stop", {"type": "content_block_stop", "index": i}),
        ]
    events += [
        ("message_delta", {"type": "message_delta", "usage": {"output_tokens": 1},
                           "delta": {"stop_reason": message["stop_reason"], "stop_sequence": None}}),
        ("message_stop", {"type": "message_stop"}),
    ]
    return "".join(f"event: {name}\ndata: {json.dumps(data)}\n\n" for name, data in events)


class Terminal:
    """The CLI in a pseudo-terminal, with what it printed kept as text."""

    def __init__(self, argv, cwd, env):
        import fcntl
        import pty
        import struct
        import termios

        self.pid, self.fd = pty.fork()
        if self.pid == 0:
            os.chdir(cwd)
            os.execve(argv[0], argv, env)
        fcntl.ioctl(self.fd, termios.TIOCSWINSZ, struct.pack("HHHH", 40, 120, 0, 0))
        self.out = bytearray()
        self.trusted = False
        threading.Thread(target=self._read, daemon=True).start()

    def _read(self):
        while True:
            try:
                chunk = os.read(self.fd, 65536)
            except OSError:
                return
            if not chunk:
                return
            self.out.extend(chunk)

    def screen(self, tail=4000):
        text = bytes(self.out[-tail * 4:]).decode("utf-8", "replace")
        text = re.sub(r"\x1b\[[0-9;?<>=]*[ -/]*[@-~]|\x1b\][^\x07\x1b]*(\x07|\x1b\\)|\x1b[@-_]", " ", text)
        return text[-tail:]

    def send(self, text):
        os.write(self.fd, text.encode())

    def close(self):
        for keys in ("\x03", "\x03"):
            try:
                self.send(keys)
            except OSError:
                break
            time.sleep(0.5)
        for sig in (None, signal.SIGTERM, signal.SIGKILL):
            if sig is not None:
                try:
                    os.kill(self.pid, sig)
                except ProcessLookupError:
                    pass
            end = time.time() + 5
            while time.time() < end:
                done, _ = os.waitpid(self.pid, os.WNOHANG)
                if done:
                    os.close(self.fd)
                    return
                time.sleep(0.1)


def wait_for(what, check, seconds, term):
    end = time.time() + seconds
    while time.time() < end:
        found = check()
        if found:
            return found
        screen = term.screen(1500).lower()
        if not term.trusted and "trust" in screen and "folder" in screen:
            term.trusted = True
            term.send("\r")  # accept a folder trust prompt, once
        time.sleep(0.25)
    raise AssertionError("timed out waiting for " + what)


def user_prompts(transcript):
    """The text of each user message in a transcript file."""
    texts = []
    for line in transcript.read_text(errors="replace").splitlines():
        try:
            row = json.loads(line)
        except ValueError:
            continue
        message = row.get("message") if isinstance(row, dict) else None
        if row.get("type") != "user" or not isinstance(message, dict):
            continue
        content = message.get("content")
        if isinstance(content, list):
            content = "".join(b.get("text", "") for b in content if isinstance(b, dict))
        if isinstance(content, str):
            texts.append(content)
    return texts


def main():
    if os.name != "posix":
        skip("needs a POSIX pseudo-terminal (the pty module)")
    cli = find_cli()
    version = check_version(cli)

    tmp = Path(tempfile.mkdtemp(prefix="tamagent-mod-e2e-")).resolve()
    home, config, project, plugin = tmp / "home", tmp / "config", tmp / "project", tmp / "plugin"
    for folder in (home / ".tamagent", config, project):
        folder.mkdir(parents=True)
    shutil.copytree(ROOT / "plugin", plugin)
    token_file = home / ".tamagent" / "hook-header"
    token_file.write_text(f"X-Tamagent-Token: {WRONG}\n")
    (home / ".tamagent" / "outbox-key").write_text(KEY + "\n")
    # Skip onboarding, the API key question and the folder trust prompt.
    (config / ".claude.json").write_text(json.dumps({
        "hasCompletedOnboarding": True,
        "theme": "dark",
        "customApiKeyResponses": {"approved": [FAKE_KEY[-20:]], "rejected": []},
        "projects": {str(project): {"hasTrustDialogAccepted": True,
                                    "hasCompletedProjectOnboarding": True}},
    }))

    stub = Stub()
    # A clean environment: nothing of a Claude Code session this may run in.
    env = {name: os.environ[name] for name in ("PATH", "LANG", "USER", "LOGNAME", "SHELL", "TMPDIR")
           if name in os.environ}
    env.update({
        "HOME": str(home),
        "CLAUDE_CONFIG_DIR": str(config),
        "TERM": "xterm-256color",
        "ANTHROPIC_API_KEY": FAKE_KEY,
        "ANTHROPIC_BASE_URL": stub.url,
        "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC": "1",
        "DISABLE_AUTOUPDATER": "1",
        "TAMAGENT_URL": stub.url,
        "TAMAGENT_NO_DOWNLOAD": "1",
    })

    print(f"Claude Code {version}, stub on {stub.url}, folder {tmp}")

    term = Terminal([cli, "--plugin-dir", str(plugin), "--allowedTools", f"Bash({SLEEP})"], project, env)
    ok = False
    try:
        wait_for("a 401 for the wrong token",
                 lambda: any(r["token"] == WRONG for r in stub.requests("GET", "/outbox")), 60, term)
        print("PASS the module polls /outbox with the token from the file")
        token_file.write_text(f"X-Tamagent-Token: {GOOD}\n")

        session = wait_for("the module to take the message", lambda: stub.taken_by, 30, term)
        print(f"PASS the module read the new token after the 401 and took the message ({session})")

        if stub.requests("REFUSED", "/outbox"):
            raise AssertionError("a poll had an Origin header or a Host that is not loopback")
        hooks = [r["data"] for r in stub.requests("POST", "/hook") if isinstance(r["data"], dict)]
        starts = {h.get("session_id") for h in hooks if h.get("hook_event_name") == "SessionStart"}
        if starts and session not in starts:
            raise AssertionError(f"polled for {session}, but SessionStart said {sorted(starts)}")

        def prompt_in_transcript():
            for path in config.glob(f"projects/*/{session}.jsonl"):
                for text in user_prompts(path):
                    if PROMPT in text:
                        return path, text
            return None

        path, text = wait_for("the prompt in the transcript", prompt_in_transcript, 30, term)
        print(f"PASS the transcript has the text as a user prompt ({path.name})")
        if any(FORGED in t for t in user_prompts(path)):
            raise AssertionError("the module submitted text from a reply with a wrong key")
        print("PASS the reply with a wrong key was dropped")
        print("     stored as typed, with no plugin frame" if text.strip() == PROMPT
              else f"     stored as {text[:120]!r}")

        def prompt_hook():
            return any(h.get("hook_event_name") == "UserPromptSubmit" and h.get("session_id") == session
                       for h in [r["data"] for r in stub.requests("POST", "/hook")]
                       if isinstance(h, dict))

        try:
            wait_for("UserPromptSubmit", prompt_hook, 10, term)
            print("PASS emit.sh posted UserPromptSubmit for the submitted prompt")
        except AssertionError:
            print("INFO no UserPromptSubmit hook event arrived in 10 s")

        def polls():
            return [r["data"] for r in stub.requests("GET", "/outbox")]

        def tool_done():
            running = False
            for poll in polls():
                running = running or poll.get("tool") == ["1"]
                if running and poll.get("tool") == ["0"]:
                    return poll
            return None

        def tool_running():
            return any(poll.get("tool") == ["1"] for poll in polls())

        wait_for("a poll with tool=1 while the Bash call runs", tool_running, 30, term)
        print(f"PASS a poll during `{SLEEP}` says tool=1")
        done = wait_for("a poll with tool=0 after the Bash call", tool_done, 30, term)
        print("PASS a poll after it says tool=0")
        now = time.time() * 1000
        for poll in polls():
            activity, tool = poll.get("activity", [""])[0], poll.get("tool", [""])[0]
            if not activity.isdigit() or abs(int(activity) - now) > 600_000 or tool not in ("0", "1"):
                raise AssertionError(f"a poll without a valid activity and tool: {poll}")
        print("PASS every poll carries activity (epoch ms) and tool")
        if int(done["activity"][0]) <= int(polls()[0]["activity"][0]):
            raise AssertionError("the activity time did not move during the turn")
        print("PASS the activity time moved during the turn")
        if any("limit_reset" in p for p in polls()):
            print("INFO a poll carried limit_reset")
        if stub.requests("POST", "/v1/messages"):
            print("INFO the stub model API was called")
        ok = True
    except AssertionError as e:
        print("FAIL " + str(e))
    finally:
        term.close()
        if VERBOSE or not ok:
            print("--- requests")
            for r in stub.log:
                print(json.dumps(r)[:300])
            print("--- last screen")
            print(term.screen(2500))
        stub.server.shutdown()
        if ok and not os.environ.get("TAMAGENT_TEST_KEEP"):
            shutil.rmtree(tmp, ignore_errors=True)
        else:
            print("kept " + str(tmp))
    print("mod e2e passed" if ok else "mod e2e FAILED")
    sys.exit(0 if ok else 1)


if __name__ == "__main__":
    main()
