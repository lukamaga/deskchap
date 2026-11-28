#!/bin/sh
# Test cases for plugin/scripts/emit.sh and start.sh, and for the app's Codex
# hook. Start them with run.sh, which sets these variables:
#   SH        shell under test (absolute path)
#   URL       base URL of the stub app
#   DEAD      base URL of a port that refuses connections (app not running)
#   HANG      base URL of a port that accepts but never answers
#   PLUGIN    the plugin folder
#   CODEX_HOOK  app/src-tauri/resources/codex-hook.sh
#   WORK      a temporary folder for this run
#   LOG       request log of the stub app
#   STATE     stub state folder (health_on switches /health on)
#   FAKES     fake uname, open, cmd, cygpath, sha256sum and curl
#   BASEPATH  system PATH without the fakes

EMIT="$PLUGIN/scripts/emit.sh"
START="$PLUGIN/scripts/start.sh"
export STATE
pass=0
fail=0

ok() {
  pass=$((pass + 1))
  echo "PASS $1"
}
bad() {
  fail=$((fail + 1))
  echo "FAIL $1"
}
check() { if eval "$2"; then ok "$1"; else bad "$1"; fi; }

# A fresh case folder $W, an empty request log and /health off.
reset() {
  : >"$LOG"
  rm -f "$STATE/health_on"
  W=$(mktemp -d "$WORK/case.XXXXXX")
  FAKE_LOG="$W/fake.log"
  export FAKE_LOG
  : >"$FAKE_LOG"
  : >"$FAKE_LOG.curl"
  : >"$FAKE_LOG.env"
  : >"$FAKE_LOG.sha256sum"
}

# Number of logged requests with this method and path.
count() {
  python3 -I -c '
import json, sys
n = 0
for line in open(sys.argv[1]):
    e = json.loads(line)
    if e["method"] == sys.argv[2] and e["path"] == sys.argv[3]:
        n += 1
print(n)' "$LOG" "$1" "$2"
}

# JSON body (sorted keys) of the first request with this method and path.
body() {
  python3 -I -c '
import json, sys
for line in open(sys.argv[1]):
    e = json.loads(line)
    if e["method"] == sys.argv[2] and e["path"] == sys.argv[3]:
        print(json.dumps(e["json"], sort_keys=True) if e["valid_json"] else "INVALID:" + e["body"])
        break' "$LOG" "$1" "$2"
}

# X-Tamagent-Token of the first request with this method and path, or None.
token() {
  python3 -I -c '
import json, sys
for line in open(sys.argv[1]):
    e = json.loads(line)
    if e["method"] == sys.argv[2] and e["path"] == sys.argv[3]:
        print(e["token"])
        break' "$LOG" "$1" "$2"
}

# "METHOD /path" of every logged request, in order.
paths() {
  python3 -I -c '
import json, sys
print(" ".join(json.loads(l)["method"] + " " + json.loads(l)["path"] for l in open(sys.argv[1])))' "$LOG"
}

# Content-Type and Origin of the first request.
headers() {
  python3 -I -c '
import json, sys
e = json.loads(open(sys.argv[1]).readline())
print(e["content_type"], e["origin"])' "$LOG"
}

sha256() {
  python3 -I -c '
import hashlib, sys
print(hashlib.sha256(open(sys.argv[1], "rb").read()).hexdigest())' "$1"
}

# Milliseconds since the epoch. date +%s has whole seconds only.
now_ms() {
  python3 -I -c 'import time; print(int(time.time() * 1000))'
}

# Writes the token header file the app writes, under the home folder $1.
token_file() {
  mkdir -p "$1/.tamagent"
  printf 'X-Tamagent-Token: %s\n' "$2" >"$1/.tamagent/hook-header"
}

echo "== emit.sh"
reset
out=$(printf '{"hook_event_name":"Stop","session_id":"s1"}' | HOME="$W/home" TAMAGENT_URL=$URL "$SH" "$EMIT"; echo "rc=$?")
check "emit prints nothing and exits 0" '[ "$out" = "rc=0" ]'
check "emit posted /hook once" '[ "$(count POST /hook)" = 1 ]'
check "emit body has the event and the session id" '[ "$(body POST /hook)" = "{\"hook_event_name\": \"Stop\", \"session_id\": \"s1\"}" ]'
check "emit sent JSON content type, no Origin" '[ "$(headers)" = "application/json None" ]'
check "emit without a header file sends no token" '[ "$(token POST /hook)" = None ]'

reset
token_file "$W/home" tok123
printf '{"session_id":"s1","transcript_path":"/t","cwd":"/w/p","hook_event_name":"UserPromptSubmit","prompt":"secret prompt"}' |
  env HOME="$W/home" TAMAGENT_URL=$URL PATH="$FAKES:$BASEPATH" "$SH" "$EMIT"
check "emit sends the token from ~/.tamagent/hook-header" '[ "$(token POST /hook)" = tok123 ]'
check "emit passes the header as a file, the token is not in argv" 'grep -qF -- "-H @$W/home/.tamagent/hook-header" "$FAKE_LOG.curl" && ! grep -q tok123 "$FAKE_LOG.curl"'
check "emit drops the prompt and transcript path" '[ "$(body POST /hook)" = "{\"cwd\": \"/w/p\", \"hook_event_name\": \"UserPromptSubmit\", \"session_id\": \"s1\"}" ]'

reset
printf '{"session_id":"s2","hook_event_name":"Notification","message":"Claude needs your permission","notification_type":"permission_prompt"}' |
  HOME="$W/home" TAMAGENT_URL=$URL "$SH" "$EMIT"
check "emit keeps notification_type, drops message" '[ "$(body POST /hook)" = "{\"hook_event_name\": \"Notification\", \"notification_type\": \"permission_prompt\", \"session_id\": \"s2\"}" ]'

reset
printf '{"session_id":"s3","transcript_path":"/t","cwd":"/w","hook_event_name":"StopFailure","error":"rate_limit","error_details":"429 Too Many Requests","last_assistant_message":"API Error: Rate limit reached"}' |
  HOME="$W/home" TAMAGENT_URL=$URL "$SH" "$EMIT"
check "emit keeps the StopFailure error, drops error_details and the message" '[ "$(body POST /hook)" = "{\"cwd\": \"/w\", \"error\": \"rate_limit\", \"hook_event_name\": \"StopFailure\", \"session_id\": \"s3\"}" ]'

# The body emit.sh posts for a StopFailure whose error is the JSON value $1.
stop_failure() {
  reset
  printf '{"session_id":"s4","hook_event_name":"StopFailure","error":%s}' "$1" | HOME="$W/home" TAMAGENT_URL=$URL "$SH" "$EMIT"
  body POST /hook
}
no_error='{"hook_event_name": "StopFailure", "session_id": "s4"}'
e40=abcdefghijklmnopqrstuvwxyz_abcdefghijklm
check "emit keeps an error of 40 characters" '[ "$(stop_failure "\"$e40\"")" = "{\"error\": \"$e40\", \"hook_event_name\": \"StopFailure\", \"session_id\": \"s4\"}" ]'
for err in "\"${e40}n\"" '"Rate Limit"' '"rate-limit"' '"server_error2"' '""' '"rate_limit\u0041"' 'null' '{"kind":"rate_limit"}'; do
  check "emit drops the error $err" '[ "$(stop_failure "$err")" = "$no_error" ]'
done

reset
printf '{"error":"overloaded","session_id":"s5","hook_event_name":"StopFailure"}' | HOME="$W/home" TAMAGENT_URL=$URL "$SH" "$EMIT"
check "emit keeps the error when it comes before hook_event_name" '[ "$(body POST /hook)" = "{\"error\": \"overloaded\", \"hook_event_name\": \"StopFailure\", \"session_id\": \"s5\"}" ]'

reset
printf '{"session_id":"s6","hook_event_name":"PostToolUseFailure","tool_name":"Bash","error":"failed"}' | HOME="$W/home" TAMAGENT_URL=$URL "$SH" "$EMIT"
check "emit sends error for StopFailure only" '[ "$(body POST /hook)" = "{\"hook_event_name\": \"PostToolUseFailure\", \"session_id\": \"s6\"}" ]'

reset
for ep in sdk-cli sdk-ts sdk-py; do
  printf '{"hook_event_name":"Stop","session_id":"s1"}' |
    env HOME="$W/home" CLAUDE_CODE_ENTRYPOINT=$ep TAMAGENT_URL=$URL "$SH" "$EMIT"
done
check "emit skips sdk-cli, sdk-ts and sdk-py runs" '[ "$(count POST /hook)" = 0 ]'
reset
for ep in cli claude-vscode claude-desktop; do
  printf '{"hook_event_name":"Stop","session_id":"s1"}' |
    env HOME="$W/home" CLAUDE_CODE_ENTRYPOINT=$ep TAMAGENT_URL=$URL "$SH" "$EMIT"
done
check "emit sends for cli, claude-vscode and claude-desktop" '[ "$(count POST /hook)" = 3 ]'

# The time bounds below are loose so a busy machine does not fail them. A
# refused connection fails at once, and curl gives up after 2 s in any case.
reset
t0=$(now_ms)
out=$(printf '{}' | HOME="$W/home" TAMAGENT_URL=$DEAD "$SH" "$EMIT"; echo "rc=$?")
t1=$(now_ms)
check "emit with app down: silent, rc 0" '[ "$out" = "rc=0" ]'
check "emit with app down returns within 5 s (took $((t1 - t0)) ms)" '[ $((t1 - t0)) -lt 5000 ]'

reset
t0=$(now_ms)
out=$(printf '{"hook_event_name":"Stop","session_id":"s1"}' | HOME="$W/home" TAMAGENT_URL=$HANG "$SH" "$EMIT"; echo "rc=$?")
t1=$(now_ms)
check "emit with a hung app: silent, rc 0" '[ "$out" = "rc=0" ]'
check "emit with a hung app stops after curl --max-time, within 5 s (took $((t1 - t0)) ms)" '[ $((t1 - t0)) -lt 5000 ]'

reset
out=$(printf '{}' | PATH=/nonexistent "$SH" "$EMIT"; echo "rc=$?")
check "emit without curl: silent, rc 0" '[ "$out" = "rc=0" ]'

reset
printf '{"a":1}' | HOME="$W/home" TAMAGENT_URL="$URL/" "$SH" "$EMIT"
check "emit trims a trailing slash in TAMAGENT_URL" '[ "$(count POST /hook)" = 1 ]'

reset
# Top-level fields come first, as Claude Code writes them. Nested keys and
# key-like text inside strings must not win.
python3 -I -c '
import json, sys
d = {
    "session_id": "s-big",
    "transcript_path": "/t/x.jsonl",
    "cwd": "/w/\u043f\u0440\u043e\u0435\u043a\u0442 \"q\" \\b",
    "hook_event_name": "PostToolUseFailure",
    "tool_name": "Bash",
    "tool_input": {"command": "make", "cwd": "/nested", "session_id": "nested"},
    "error": "x" * 300000 + " \"session_id\": \"fake\" ",
    "q": "a\"b\\c\nd",
}
with open(sys.argv[1], "w", encoding="utf-8") as f:
    f.write(json.dumps(d, ensure_ascii=False))' "$W/big.json"
want=$(python3 -I -c '
import json, sys
d = json.load(open(sys.argv[1], encoding="utf-8"))
print(json.dumps({k: d[k] for k in ("cwd", "hook_event_name", "session_id")}, sort_keys=True))' "$W/big.json")
HOME="$W/home" TAMAGENT_URL=$URL "$SH" "$EMIT" <"$W/big.json"
check "emit trims a 300 KB body to the top-level fields, escapes and UTF-8 kept" '[ "$(body POST /hook)" = "$want" ]'

echo "== emit.sh, Windows (simulated): header file from USERPROFILE"
reset
# cygpath -m gives C:/Users/T/..., a relative path here, so run inside $W/cwd.
mkdir -p "$W/cwd/C:/Users/T"
token_file "$W/cwd/C:/Users/T" tokwin
(cd "$W/cwd" && printf '{"hook_event_name":"Stop","session_id":"w1"}' |
  env FAKE_UNAME=MINGW64_NT-10.0-19045 FAKE_ROOT="$W/root" USERPROFILE='C:\Users\T' HOME="$W/home" \
    TAMAGENT_URL=$URL PATH="$FAKES:$BASEPATH" "$SH" "$EMIT")
check "emit sends the token from %USERPROFILE%, path from cygpath -m" '[ "$(token POST /hook)" = tokwin ] && grep -qF -- "-H @C:/Users/T/.tamagent/hook-header" "$FAKE_LOG.curl"'

echo "== codex-hook.sh (the hook the app writes for Codex)"
reset
token_file "$W/home" tokcx
out=$(printf '{"session_id":"c1","transcript_path":null,"cwd":"/w/p","hook_event_name":"SessionStart","model":"gpt-5","source":"startup"}' |
  env HOME="$W/home" TAMAGENT_URL=$URL PATH="$FAKES:$BASEPATH" "$SH" "$CODEX_HOOK"; echo "rc=$?")
check "codex hook prints nothing and exits 0" '[ "$out" = "rc=0" ]'
check "codex hook body: event, session, cwd and agent" '[ "$(body POST /hook)" = "{\"agent\": \"codex\", \"cwd\": \"/w/p\", \"hook_event_name\": \"SessionStart\", \"session_id\": \"c1\"}" ]'
check "codex hook sends the token from ~/.tamagent/hook-header as a file" '[ "$(token POST /hook)" = tokcx ] && grep -qF -- "-H @$W/home/.tamagent/hook-header" "$FAKE_LOG.curl" && ! grep -q tokcx "$FAKE_LOG.curl"'
check "codex hook sent JSON content type, no Origin" '[ "$(headers)" = "application/json None" ]'

reset
printf '{"session_id":"c2","transcript_path":"/t","cwd":"/w","hook_event_name":"PostModelRequest","model":"m","turn_id":"t1","status":"failed","error":"stream disconnected","attempt_number":1,"token_usage":null}' |
  HOME="$W/home" TAMAGENT_URL=$URL "$SH" "$CODEX_HOOK"
check "codex hook keeps the status of PostModelRequest, drops its error" '[ "$(body POST /hook)" = "{\"agent\": \"codex\", \"cwd\": \"/w\", \"hook_event_name\": \"PostModelRequest\", \"session_id\": \"c2\", \"status\": \"failed\"}" ]'

reset
printf '{"session_id":"c3","transcript_path":"/t","cwd":"/w","hook_event_name":"PreToolUse","model":"m","turn_id":"t1","tool_name":"update_plan","tool_input":{"plan":[{"step":"a","status":"completed"}],"cwd":"/nested","session_id":"nested"}}' |
  HOME="$W/home" TAMAGENT_URL=$URL "$SH" "$CODEX_HOOK"
check "codex hook ignores a status and keys inside tool input" '[ "$(body POST /hook)" = "{\"agent\": \"codex\", \"cwd\": \"/w\", \"hook_event_name\": \"PreToolUse\", \"session_id\": \"c3\"}" ]'

reset
python3 -I -c '
import json, sys
d = {
    "session_id": "c4",
    "transcript_path": "/t/x.jsonl",
    "cwd": "/w/caf\u00e9 \u4e16 \"q\" \\b",
    "hook_event_name": "UserPromptSubmit",
    "model": "m",
    "prompt": "secret \"status\": \"failed\" " + "x" * 300000,
}
with open(sys.argv[1], "w", encoding="utf-8") as f:
    f.write(json.dumps(d, ensure_ascii=False, indent=2))' "$W/big.json"
want=$(python3 -I -c '
import json, sys
d = json.load(open(sys.argv[1], encoding="utf-8"))
out = {k: d[k] for k in ("cwd", "hook_event_name", "session_id")}
out["agent"] = "codex"
print(json.dumps(out, sort_keys=True))' "$W/big.json")
HOME="$W/home" TAMAGENT_URL=$URL "$SH" "$CODEX_HOOK" <"$W/big.json"
check "codex hook drops the prompt; escapes and UTF-8 kept in a 300 KB pretty input" '[ "$(body POST /hook)" = "$want" ]'

reset
printf '' | HOME="$W/home" TAMAGENT_URL=$URL "$SH" "$CODEX_HOOK"
check "codex hook with empty input posts only the agent" '[ "$(body POST /hook)" = "{\"agent\": \"codex\"}" ]'

reset
t0=$(now_ms)
out=$(printf '{"hook_event_name":"Stop","session_id":"c5"}' | HOME="$W/home" TAMAGENT_URL=$DEAD "$SH" "$CODEX_HOOK"; echo "rc=$?")
t1=$(now_ms)
check "codex hook with app down: silent, rc 0, within 5 s (took $((t1 - t0)) ms)" '[ "$out" = "rc=0" ] && [ $((t1 - t0)) -lt 5000 ]'

reset
t0=$(now_ms)
out=$(printf '{"hook_event_name":"Stop","session_id":"c5"}' | HOME="$W/home" TAMAGENT_URL=$HANG "$SH" "$CODEX_HOOK"; echo "rc=$?")
t1=$(now_ms)
check "codex hook with a hung app: silent, rc 0, within 5 s (took $((t1 - t0)) ms)" '[ "$out" = "rc=0" ] && [ $((t1 - t0)) -lt 5000 ]'

reset
out=$(printf '{}' | PATH=/nonexistent "$SH" "$CODEX_HOOK"; echo "rc=$?")
check "codex hook without curl: silent, rc 0" '[ "$out" = "rc=0" ]'

echo "== start.sh, app answers /health"
reset
touch "$STATE/health_on"
out=$(env CLAUDE_PLUGIN_OPTION_PET='ko"ra\l
l' CLAUDE_PLUGIN_OPTION_SIZE=0176 CLAUDE_PLUGIN_OPTION_SHOW=always TAMAGENT_URL=$URL \
  PATH="$FAKES:$BASEPATH" HOME="$W/home" "$SH" "$START"; echo "rc=$?")
check "start prints nothing and exits 0" '[ "$out" = "rc=0" ]'
check "start posted /config once" '[ "$(count POST /config)" = 1 ]'
check "config JSON escaped and size normalized" '[ "$(body POST /config)" = "{\"pet\": \"ko\\\"ra\\\\ll\", \"show\": \"always\", \"size\": 176}" ]'
check "start did not launch anything" '[ ! -s "$FAKE_LOG" ]'
check "start wrote nothing in HOME" '[ ! -e "$W/home" ]'
check "no header file: no token on /config" '[ "$(token POST /config)" = None ]'

reset
touch "$STATE/health_on"
token_file "$W/home" tok456
env CLAUDE_PLUGIN_OPTION_SIZE=96 TAMAGENT_URL=$URL PATH="$FAKES:$BASEPATH" HOME="$W/home" "$SH" "$START"
check "start sends the token on /config" '[ "$(token POST /config)" = tok456 ] && [ "$(body POST /config)" = "{\"size\": 96}" ]'
check "start passes the header as a file, the token is not in argv" 'grep -qF -- "-H @$W/home/.tamagent/hook-header" "$FAKE_LOG.curl" && ! grep -q tok456 "$FAKE_LOG.curl"'

reset
touch "$STATE/health_on"
env -u CLAUDE_PLUGIN_OPTION_PET CLAUDE_PLUGIN_OPTION_SIZE=abc CLAUDE_PLUGIN_OPTION_SHOW=with-claude \
  HOME="$W/home" TAMAGENT_URL=$URL "$SH" "$START"
check "bad size is left out, unset pet is left out" '[ "$(body POST /config)" = "{\"show\": \"with-claude\"}" ]'

reset
touch "$STATE/health_on"
env CLAUDE_PLUGIN_OPTION_PET= CLAUDE_PLUGIN_OPTION_SIZE=120.0 CLAUDE_PLUGIN_OPTION_SHOW=always \
  HOME="$W/home" TAMAGENT_URL=$URL "$SH" "$START"
check "empty pet kept as empty string, 120.0 becomes 120" '[ "$(body POST /config)" = "{\"pet\": \"\", \"show\": \"always\", \"size\": 120}" ]'

reset
touch "$STATE/health_on"
env -i PATH="$BASEPATH" HOME="$W/home" TAMAGENT_URL=$URL "$SH" "$START"
check "no options in env: posts {}" '[ "$(body POST /config)" = "{}" ]'

echo "== SessionStart command from hooks.json: start.sh then emit.sh share stdin"
reset
touch "$STATE/health_on"
session_cmd=$(python3 -I -c '
import json, sys
print(json.load(open(sys.argv[1]))["hooks"]["SessionStart"][0]["hooks"][0]["command"])' "$PLUGIN/hooks/hooks.json")
printf '{"session_id":"s9","hook_event_name":"SessionStart","source":"startup"}' |
  env CLAUDE_PLUGIN_ROOT="$PLUGIN" CLAUDE_PLUGIN_OPTION_SIZE=96 HOME="$W/home" TAMAGENT_URL=$URL "$SH" -c "$session_cmd"
check "order is health, config, hook" '[ "$(paths)" = "GET /health POST /config POST /hook" ]'
check "emit still got the hook input" '[ "$(body POST /hook)" = "{\"hook_event_name\": \"SessionStart\", \"session_id\": \"s9\"}" ]'

echo "== start.sh, TAMAGENT_NO_DOWNLOAD=1, no app, app down"
reset
t0=$(now_ms)
out=$(cd "$W" && env TAMAGENT_NO_DOWNLOAD=1 TAMAGENT_URL=$URL PATH="$FAKES:$BASEPATH" HOME="$W/home" \
  FIXTURES="$W/none" "$SH" "$START"; echo "rc=$?")
t1=$(now_ms)
check "silent, rc 0" '[ "$out" = "rc=0" ]'
# The wait for /health after a launch takes 5 s, so anything under 4 s means
# start.sh did not wait.
check "returns without the 5 s wait (took $((t1 - t0)) ms)" '[ $((t1 - t0)) -lt 4000 ]'
check "no launch, no download" '[ ! -s "$FAKE_LOG" ] && ! grep -q releases "$FAKE_LOG.curl"'
check "no files written (HOME, data, cwd)" '[ ! -e "$W/home" ] && [ -z "$(ls "$W" | grep -v fake.log)" ]'
check "only one /health probe, no /config" '[ "$(paths)" = "GET /health" ]'

echo "== start.sh, app hangs, no app installed"
reset
t0=$(now_ms)
out=$(env TAMAGENT_NO_DOWNLOAD=1 TAMAGENT_URL=$HANG PATH="$FAKES:$BASEPATH" HOME="$W/home" \
  FIXTURES="$W/none" "$SH" "$START"; echo "rc=$?")
t1=$(now_ms)
check "silent, rc 0, /health probe stops within 4 s (took $((t1 - t0)) ms)" '[ "$out" = "rc=0" ] && [ $((t1 - t0)) -lt 4000 ]'

echo "== start.sh, TAMAGENT_NO_DOWNLOAD set but empty also blocks download"
reset
mkdir -p "$W/fx"
env TAMAGENT_NO_DOWNLOAD= TAMAGENT_URL=$URL PATH="$FAKES:$BASEPATH" HOME="$W/home" FIXTURES="$W/fx" \
  CLAUDE_PLUGIN_DATA="$W/data" "$SH" "$START"
check "no download attempt" '! grep -q releases "$FAKE_LOG.curl" && [ ! -e "$W/data" ]'

echo "== start.sh, macOS, app installed, becomes healthy after launch"
reset
mkdir -p "$W/home/Applications/Tamagent.app/Contents"
env FAKE_HEALTH_ON_LAUNCH=1 CLAUDE_PLUGIN_OPTION_SHOW=always CLAUDE_CONFIG_DIR="$W/claude-work" \
  TAMAGENT_URL=$URL PATH="$FAKES:$BASEPATH" HOME="$W/home" "$SH" "$START"
check "launched with open -g" '[ "$(cat "$FAKE_LOG")" = "open -g $W/home/Applications/Tamagent.app" ]'
check "CLAUDE_CONFIG_DIR cleared for the launch" '[ "$(cat "$FAKE_LOG.env")" = "CLAUDE_CONFIG_DIR=<unset>" ]'
check "config posted after launch" '[ "$(body POST /config)" = "{\"show\": \"always\"}" ]'

echo "== start.sh, macOS, app installed, never healthy"
reset
mkdir -p "$W/home/Applications/Tamagent.app/Contents"
t0=$(now_ms)
env TAMAGENT_URL=$URL PATH="$FAKES:$BASEPATH" HOME="$W/home" "$SH" "$START"
t1=$(now_ms)
check "gives up after about 5 s (took $((t1 - t0)) ms)" '[ $((t1 - t0)) -ge 3500 ] && [ $((t1 - t0)) -lt 9000 ]'
check "no /config without health" '[ "$(count POST /config)" = 0 ]'

echo "== start.sh, TAMAGENT_APP"
reset
mkdir -p "$W/dev/Tamagent.app"
env FAKE_HEALTH_ON_LAUNCH=1 TAMAGENT_APP="$W/dev/Tamagent.app" TAMAGENT_URL=$URL PATH="$FAKES:$BASEPATH" \
  HOME="$W/home" "$SH" "$START"
check "TAMAGENT_APP .app launched with open -g" '[ "$(cat "$FAKE_LOG")" = "open -g $W/dev/Tamagent.app" ]'
reset
printf '#!/bin/sh\ntouch "$STATE/health_on"\n' >"$W/devbin"
chmod +x "$W/devbin"
env TAMAGENT_APP="$W/devbin" TAMAGENT_URL=$URL PATH="$FAKES:$BASEPATH" HOME="$W/home" "$SH" "$START"
check "TAMAGENT_APP binary run directly, config posted" '[ "$(count POST /config)" = 1 ]'
reset
env TAMAGENT_APP="$W/missing.app" TAMAGENT_URL=$URL PATH="$FAKES:$BASEPATH" HOME="$W/home" \
  CLAUDE_PLUGIN_DATA="$W/data" FIXTURES="$W/fx" "$SH" "$START"
check "missing TAMAGENT_APP: no launch, no download" '[ ! -s "$FAKE_LOG" ] && ! grep -q releases "$FAKE_LOG.curl" && [ ! -e "$W/data" ]'

echo "== start.sh, macOS download"
reset
FX="$W/fx"
mkdir -p "$FX/src/Tamagent.app/Contents/MacOS"
echo app >"$FX/src/Tamagent.app/Contents/MacOS/Tamagent"
tar -czf "$FX/Tamagent-macos-universal.app.tar.gz" -C "$FX/src" Tamagent.app
h=$(sha256 "$FX/Tamagent-macos-universal.app.tar.gz")
# Same layout as the release job writes: "<hash>  <bare file name>".
printf '%s  Tamagent-windows-x64.exe\n%s  Tamagent-macos-universal.app.tar.gz\n' \
  0000000000000000000000000000000000000000000000000000000000000000 "$h" >"$FX/SHA256SUMS"
env FAKE_HEALTH_ON_LAUNCH=1 CLAUDE_PLUGIN_OPTION_SIZE=240 TAMAGENT_URL=$URL PATH="$FAKES:$BASEPATH" \
  HOME="$W/home" CLAUDE_PLUGIN_DATA="$W/data" FIXTURES="$FX" "$SH" "$START"
check "installed to ~/Applications/Tamagent.app" '[ "$(cat "$W/home/Applications/Tamagent.app/Contents/MacOS/Tamagent")" = app ]'
check "launched the installed app" '[ "$(cat "$FAKE_LOG")" = "open -g $W/home/Applications/Tamagent.app" ]'
check "config posted" '[ "$(body POST /config)" = "{\"size\": 240}" ]'
check "stamp written, temp dir and install lock removed" '[ -s "$W/data/last-download-attempt" ] && [ -z "$(ls "$W/data" | grep "^download[.]")" ] && [ ! -e "$W/data/install.lock" ]'
check "downloads used https only flags" '[ "$(grep -c "releases/latest/download" "$FAKE_LOG.curl")" = 2 ] && grep releases "$FAKE_LOG.curl" | grep -q -- "--proto =https --proto-redir =https"'

echo "== start.sh, second attempt within the hour"
rm -rf "$W/home/Applications/Tamagent.app"
: >"$FAKE_LOG"
: >"$FAKE_LOG.curl"
rm -f "$STATE/health_on"
env TAMAGENT_URL=$URL PATH="$FAKES:$BASEPATH" HOME="$W/home" CLAUDE_PLUGIN_DATA="$W/data" FIXTURES="$FX" "$SH" "$START"
check "no second download within an hour" '! grep -q releases "$FAKE_LOG.curl" && [ ! -e "$W/home/Applications/Tamagent.app" ] && [ ! -e "$W/data/install.lock" ]'
echo $(($(date +%s) - 3601)) >"$W/data/last-download-attempt"
mkdir -p "$W/data/download.99999/junk"
env FAKE_HEALTH_ON_LAUNCH=1 TAMAGENT_URL=$URL PATH="$FAKES:$BASEPATH" HOME="$W/home" CLAUDE_PLUGIN_DATA="$W/data" \
  FIXTURES="$FX" "$SH" "$START"
check "downloads again after an hour and cleans old temp dirs" '[ -d "$W/home/Applications/Tamagent.app" ] && [ ! -e "$W/data/download.99999" ]'

echo "== start.sh, checksum mismatch"
reset
FX2="$W/fx2"
mkdir -p "$FX2"
cp "$FX/Tamagent-macos-universal.app.tar.gz" "$FX2/"
printf '%s  Tamagent-macos-universal.app.tar.gz\n' \
  1111111111111111111111111111111111111111111111111111111111111111 >"$FX2/SHA256SUMS"
env FAKE_HEALTH_ON_LAUNCH=1 TAMAGENT_URL=$URL PATH="$FAKES:$BASEPATH" HOME="$W/home" CLAUDE_PLUGIN_DATA="$W/data" \
  FIXTURES="$FX2" "$SH" "$START"
check "bad checksum: not installed, not launched, temp and lock removed" '[ ! -e "$W/home/Applications" ] && [ ! -s "$FAKE_LOG" ] && [ -z "$(ls "$W/data" | grep -v last-download-attempt)" ]'
reset
mkdir -p "$W/fx3"
cp "$FX/Tamagent-macos-universal.app.tar.gz" "$W/fx3/"
env TAMAGENT_URL=$URL PATH="$FAKES:$BASEPATH" HOME="$W/home" CLAUDE_PLUGIN_DATA="$W/data" FIXTURES="$W/fx3" \
  "$SH" "$START"
check "missing SHA256SUMS: not installed" '[ ! -e "$W/home/Applications" ] && [ ! -s "$FAKE_LOG" ]'
reset
mkdir -p "$W/fx4"
printf 'not a tarball' >"$W/fx4/Tamagent-macos-universal.app.tar.gz"
printf '%s  Tamagent-macos-universal.app.tar.gz\n' "$(sha256 "$W/fx4/Tamagent-macos-universal.app.tar.gz")" >"$W/fx4/SHA256SUMS"
env TAMAGENT_URL=$URL PATH="$FAKES:$BASEPATH" HOME="$W/home" CLAUDE_PLUGIN_DATA="$W/data" FIXTURES="$W/fx4" \
  "$SH" "$START"
check "broken tarball with matching sum: not installed" '[ ! -e "$W/home/Applications/Tamagent.app" ] && [ ! -s "$FAKE_LOG" ]'

echo "== start.sh, install lock"
reset
mkdir -p "$W/data/install.lock"
env FAKE_HEALTH_ON_LAUNCH=1 TAMAGENT_URL=$URL PATH="$FAKES:$BASEPATH" HOME="$W/home" CLAUDE_PLUGIN_DATA="$W/data" \
  FIXTURES="$FX" "$SH" "$START"
check "fresh lock: no download, lock kept, no stamp" '! grep -q releases "$FAKE_LOG.curl" && [ -d "$W/data/install.lock" ] && [ ! -e "$W/data/last-download-attempt" ]'
touch -t 202001010000 "$W/data/install.lock"
env FAKE_HEALTH_ON_LAUNCH=1 TAMAGENT_URL=$URL PATH="$FAKES:$BASEPATH" HOME="$W/home" CLAUDE_PLUGIN_DATA="$W/data" \
  FIXTURES="$FX" "$SH" "$START"
check "lock older than an hour: download, install, lock removed" '[ -d "$W/home/Applications/Tamagent.app" ] && [ ! -e "$W/data/install.lock" ] && [ ! -e "$W/home/Applications/Tamagent.app/Tamagent.app" ]'

echo "== start.sh, three sessions start at once"
reset
for i in 1 2 3; do
  env FAKE_HEALTH_ON_LAUNCH=1 TAMAGENT_URL=$URL PATH="$FAKES:$BASEPATH" HOME="$W/home" CLAUDE_PLUGIN_DATA="$W/data" \
    FIXTURES="$FX" "$SH" "$START" &
done
wait
parallel_ok='[ "$(grep -c "releases/latest/download/Tamagent" "$FAKE_LOG.curl")" = 1 ] && [ -d "$W/home/Applications/Tamagent.app" ] && [ ! -e "$W/home/Applications/Tamagent.app/Tamagent.app" ]'
check "one download, one app, nothing nested" "$parallel_ok"
if ! eval "$parallel_ok"; then
  # Details for a failure that has shown up only on some runners.
  echo "   downloads: $(grep -c "releases/latest/download/Tamagent" "$FAKE_LOG.curl")"
  ls -la "$W/home/Applications" "$W/data" 2>&1 | sed 's/^/   /'
  sed 's/^/   log: /' "$FAKE_LOG"
fi
check "no lock or temp dir left" '[ -z "$(ls "$W/data" | grep -v last-download-attempt)" ]'

echo "== start.sh, default data dir is ~/.tamagent"
reset
env -u CLAUDE_PLUGIN_DATA TAMAGENT_URL=$URL PATH="$FAKES:$BASEPATH" HOME="$W/home" FIXTURES="$W/none" "$SH" "$START"
check "stamp in HOME/.tamagent" '[ -s "$W/home/.tamagent/last-download-attempt" ]'

echo "== start.sh, Windows (simulated: fake uname, cygpath, cmd)"
reset
FAKE_ROOT="$W/root"
export FAKE_ROOT
WFX="$W/wfx"
mkdir -p "$WFX"
printf 'MZfake' >"$WFX/Tamagent-windows-x64.exe"
wh=$(sha256 "$WFX/Tamagent-windows-x64.exe" | tr a-f A-F)
printf '%s *Tamagent-windows-x64.exe\r\n' "$wh" >"$WFX/SHA256SUMS"
env FAKE_UNAME=MINGW64_NT-10.0-19045 FAKE_HEALTH_ON_LAUNCH=1 CLAUDE_PLUGIN_OPTION_SHOW=always \
  LOCALAPPDATA='C:\Users\T\AppData\Local' CLAUDE_PLUGIN_DATA='C:\Users\T\.claude\plugins\data\tamagent-tamagent' \
  TAMAGENT_URL=$URL PATH="$FAKES:$BASEPATH" HOME="$FAKE_ROOT/c/Users/T" FIXTURES="$WFX" "$SH" "$START"
check "exe installed under LOCALAPPDATA/Programs/Tamagent" '[ "$(cat "$FAKE_ROOT/c/Users/T/AppData/Local/Programs/Tamagent/Tamagent.exe")" = MZfake ]'
check "stamp under converted CLAUDE_PLUGIN_DATA" '[ -s "$FAKE_ROOT/c/Users/T/.claude/plugins/data/tamagent-tamagent/last-download-attempt" ]'
check "sha256sum used, upper-case, *name and CRLF sums accepted" 'grep -q "^sha256sum " "$FAKE_LOG.sha256sum"'
check "launched with cmd /c start \"\" <windows path>" 'grep -qF "cmd [/c] [start] [] [C:\\Users\\T\\AppData\\Local\\Programs\\Tamagent\\Tamagent.exe] MSYS_NO_PATHCONV=1 MSYS2_ARG_CONV_EXCL=*" "$FAKE_LOG"'
check "config posted" '[ "$(body POST /config)" = "{\"show\": \"always\"}" ]'

reset
mkdir -p "$FAKE_ROOT/c/Users/T/AppData/Local/Programs/Tamagent"
printf 'MZ' >"$FAKE_ROOT/c/Users/T/AppData/Local/Programs/Tamagent/Tamagent.exe"
env FAKE_UNAME=MINGW64_NT-10.0-19045 FAKE_HEALTH_ON_LAUNCH=1 LOCALAPPDATA='C:\Users\T\AppData\Local' \
  TAMAGENT_URL=$URL PATH="$FAKES:$BASEPATH" HOME="$FAKE_ROOT/c/Users/T" FIXTURES="$W/none" "$SH" "$START"
check "installed exe launched, no download" 'grep -q "^cmd " "$FAKE_LOG" && ! grep -q releases "$FAKE_LOG.curl"'

reset
env FAKE_UNAME=MINGW64_NT-10.0-19045 FAKE_HEALTH_ON_LAUNCH=1 TAMAGENT_APP='C:\dev\tamagent\target\debug\tamagent.exe' \
  TAMAGENT_URL=$URL PATH="$FAKES:$BASEPATH" HOME="$FAKE_ROOT/c/Users/T" "$SH" "$START"
check "Windows TAMAGENT_APP missing: nothing launched" '[ ! -s "$FAKE_LOG" ]'
mkdir -p "$FAKE_ROOT/c/dev/tamagent/target/debug"
printf 'MZ' >"$FAKE_ROOT/c/dev/tamagent/target/debug/tamagent.exe"
env FAKE_UNAME=MINGW64_NT-10.0-19045 FAKE_HEALTH_ON_LAUNCH=1 TAMAGENT_APP='C:\dev\tamagent\target\debug\tamagent.exe' \
  TAMAGENT_URL=$URL PATH="$FAKES:$BASEPATH" HOME="$FAKE_ROOT/c/Users/T" "$SH" "$START"
check "Windows TAMAGENT_APP with backslashes launched" 'grep -qF "[C:\\dev\\tamagent\\target\\debug\\tamagent.exe]" "$FAKE_LOG"'

echo "== start.sh, Windows, NSIS install and CLAUDE_CONFIG_DIR"
reset
FAKE_ROOT="$W/root"
mkdir -p "$FAKE_ROOT/c/Users/T/AppData/Local/Tamagent" "$FAKE_ROOT/c/Users/T/AppData/Local/Programs/Tamagent"
printf 'MZ' >"$FAKE_ROOT/c/Users/T/AppData/Local/Tamagent/Tamagent.exe"
printf 'MZ' >"$FAKE_ROOT/c/Users/T/AppData/Local/Programs/Tamagent/Tamagent.exe"
env FAKE_UNAME=MINGW64_NT-10.0-19045 FAKE_HEALTH_ON_LAUNCH=1 LOCALAPPDATA='C:\Users\T\AppData\Local' \
  CLAUDE_CONFIG_DIR='C:\Users\T\.claude-work' TAMAGENT_URL=$URL PATH="$FAKES:$BASEPATH" HOME="$FAKE_ROOT/c/Users/T" \
  FIXTURES="$W/none" "$SH" "$START"
check "NSIS install in LOCALAPPDATA/Tamagent comes first" '[ "$(grep -c "^cmd " "$FAKE_LOG")" = 1 ] && grep -qF "[C:\\Users\\T\\AppData\\Local\\Tamagent\\Tamagent.exe]" "$FAKE_LOG"'
check "CLAUDE_CONFIG_DIR cleared for the launch" 'grep -qF "CLAUDE_CONFIG_DIR=<unset>" "$FAKE_LOG"'
check "no download" '! grep -q releases "$FAKE_LOG.curl"'

echo "== start.sh, Windows without cygpath (tr fallback)"
reset
NOCYG="$W/nocyg"
mkdir -p "$NOCYG" "$W/cwd"
for f in cmd curl sha256sum uname; do ln -s "$FAKES/$f" "$NOCYG/$f"; done
(cd "$W/cwd" && env FAKE_UNAME=MINGW64_NT-10.0-19045 FAKE_HEALTH_ON_LAUNCH=1 LOCALAPPDATA='C:\Users\T\AppData\Local' \
  CLAUDE_PLUGIN_DATA='C:\Users\T\.claude\plugins\data\tamagent-tamagent' \
  TAMAGENT_URL=$URL PATH="$NOCYG:$BASEPATH" HOME="$W/cwd/home" FIXTURES="$WFX" "$SH" "$START")
check "paths become C:/... and install works" '[ -f "$W/cwd/C:/Users/T/AppData/Local/Programs/Tamagent/Tamagent.exe" ] && grep -qF "[C:/Users/T/AppData/Local/Programs/Tamagent/Tamagent.exe]" "$FAKE_LOG"'

echo "== no test reached the network"
check "fake curl saw no unexpected URL" '! cat "$WORK"/case.*/fake.log.curl | grep -q "^unexpected URL"'

echo
echo "passed: $pass, failed: $fail"
[ "$fail" -eq 0 ]
