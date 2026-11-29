#!/bin/sh
# Tests for the plugin hooks: plugin/hooks/hooks.json, plugin/scripts/emit.sh
# and plugin/scripts/start.sh, and for the Codex hook the app writes,
# app/src-tauri/resources/codex-hook.sh. They live outside plugin/ so they are
# not copied into every plugin install.
#
# Usage, from anywhere:  sh tests/plugin/run.sh
#
# Starts stub.py, a stand-in for the Deskchap app, on a free loopback port and
# runs cases.sh once under each shell it finds (sh, dash, bash). Fake uname,
# open, cmd, cygpath, sha256sum and curl simulate macOS and Windows (Git Bash)
# and serve release downloads from local files. Nothing is downloaded, and
# nothing is written outside a temporary folder. Then mod_unit.mjs tests the
# hooks module, plugin/hooks/register.ts, with a fake engine, when a Node that
# reads TypeScript is found.
#
# Needs python3, curl and tar.
#   DESKCHAP_TEST_SHELLS="sh bash"  shells to run the cases under
#   DESKCHAP_TEST_KEEP=1            keep the temporary folder
#   DESKCHAP_TEST_NODE=/path/node   the Node for mod_unit.mjs (default: node)

set -u

here=$(cd "$(dirname "$0")" && pwd)
plugin=$(cd "$here/../../plugin" && pwd)

for tool in python3 curl tar; do
  if ! command -v "$tool" >/dev/null 2>&1; then
    echo "run.sh: $tool is required" >&2
    exit 2
  fi
done

# The scripts read these. Drop values from the calling environment, for
# example when this runs inside a Claude Code session.
unset DESKCHAP_URL DESKCHAP_APP DESKCHAP_NO_DOWNLOAD DESKCHAP_PORT DESKCHAP_OFF \
  CLAUDE_PLUGIN_ROOT CLAUDE_PLUGIN_DATA CLAUDE_CODE_ENTRYPOINT CLAUDE_CONFIG_DIR USERPROFILE \
  CLAUDE_PLUGIN_OPTION_PET CLAUDE_PLUGIN_OPTION_SIZE CLAUDE_PLUGIN_OPTION_SHOW \
  LOCALAPPDATA MSYS_NO_PATHCONV MSYS2_ARG_CONV_EXCL FIXTURES FAKE_UNAME FAKE_HEALTH_ON_LAUNCH \
  FAKE_ROOT FAKE_LOG

tmp_root=${TMPDIR:-/tmp}
tmp_root=${tmp_root%/}
root=$(mktemp -d "$tmp_root/deskchap-tests.XXXXXX") || exit 2
stub_pid=""

cleanup() {
  if [ -n "$stub_pid" ]; then
    kill "$stub_pid" 2>/dev/null
    wait "$stub_pid" 2>/dev/null
  fi
  if [ -n "${DESKCHAP_TEST_KEEP:-}" ]; then
    echo "kept $root"
  else
    rm -rf "$root"
  fi
}
trap cleanup EXIT
trap 'exit 130' HUP INT TERM

# A case that forgets to set HOME must not touch the real one.
HOME="$root/home"
export HOME

# Copies of the fakes, so a checkout without exec bits still works.
FAKES="$root/fakes"
mkdir "$FAKES"
cp "$here"/fakes/* "$FAKES"/
chmod +x "$FAKES"/*

REAL_CURL=$(command -v curl)
REAL_SHA256SUM=$(command -v sha256sum 2>/dev/null || true)
BASEPATH="$(dirname "$REAL_CURL"):/usr/bin:/bin:/usr/sbin:/sbin"
export FAKES REAL_CURL REAL_SHA256SUM BASEPATH

LOG="$root/requests.jsonl"
STATE="$root/state"
mkdir "$STATE"
: >"$LOG"
export LOG STATE

python3 -I "$here/stub.py" "$root/ports" "$LOG" "$STATE" &
stub_pid=$!
i=0
while [ ! -s "$root/ports" ]; do
  i=$((i + 1))
  if [ "$i" -gt 300 ] || ! kill -0 "$stub_pid" 2>/dev/null; then
    echo "run.sh: the stub app did not start" >&2
    exit 2
  fi
  sleep 0.1
done
read -r port dead_port hang_port <"$root/ports"
URL="http://127.0.0.1:$port"
DEAD="http://127.0.0.1:$dead_port"
HANG="http://127.0.0.1:$hang_port"
PLUGIN=$plugin
CODEX_HOOK=$(cd "$here/../../app/src-tauri/resources" && pwd)/codex-hook.sh
export URL DEAD HANG PLUGIN CODEX_HOOK
echo "stub app on $URL, refused port $dead_port, hanging port $hang_port"

failed=0

echo
echo "### hooks.json"
python3 -I - "$plugin" <<'EOF' || failed=$((failed + 1))
import json, os, sys

plugin = sys.argv[1]
hooks = json.load(open(os.path.join(plugin, "hooks", "hooks.json")))["hooks"]
events = ["SessionStart", "UserPromptSubmit", "PermissionRequest", "Notification",
          "PostToolUseFailure", "Stop", "StopFailure", "SessionEnd"]
emit = 'sh "${CLAUDE_PLUGIN_ROOT}/scripts/emit.sh"'
start = 'sh "${CLAUDE_PLUGIN_ROOT}/scripts/start.sh"'
bad = 0

def check(name, cond):
    global bad
    print(("PASS " if cond else "FAIL ") + name)
    bad += 0 if cond else 1

check("events are the 8 from the contract", sorted(hooks) == sorted(events))
for event in events:
    cmds = [h for group in hooks.get(event, []) for h in group.get("hooks", [])]
    check(event + ": one command hook, async", len(cmds) == 1
          and cmds[0].get("type") == "command" and cmds[0].get("async") is True)
    command = cmds[0].get("command", "") if cmds else ""
    if event == "SessionStart":
        check(event + ": start.sh, then emit.sh", command == start + "; " + emit)
    else:
        check(event + ": emit.sh", command == emit)
for script in ("emit.sh", "start.sh"):
    check("scripts/" + script + " exists", os.path.isfile(os.path.join(plugin, "scripts", script)))
check("plugin/ has no tests folder (tests are not installed)", not os.path.exists(os.path.join(plugin, "tests")))
sys.exit(1 if bad else 0)
EOF

shells=${DESKCHAP_TEST_SHELLS:-sh dash bash}
seen=" "
ran=0
for name in $shells; do
  path=$(command -v "$name" 2>/dev/null) || continue
  real=$(python3 -I -c 'import os, sys; print(os.path.realpath(sys.argv[1]))' "$path")
  case "$seen" in *" $real "*) continue ;; esac
  seen="$seen$real "
  ran=$((ran + 1))
  echo
  echo "### cases under $name ($real)"
  WORK="$root/work-$name"
  mkdir "$WORK"
  if ! WORK="$WORK" SH="$path" "$path" "$here/cases.sh"; then
    failed=$((failed + 1))
  fi
done

# The hooks module needs a Node that reads TypeScript: 22.18 or later as it is,
# 22.6 or later with --experimental-strip-types. Without one it is skipped.
groups=$((ran + 1))
node_bin=${DESKCHAP_TEST_NODE:-node}
node_flags=""
if "$node_bin" --no-warnings -e 'process.exit(process.features.typescript ? 0 : 1)' >/dev/null 2>&1; then
  node_flags="--no-warnings"
elif "$node_bin" --no-warnings --experimental-strip-types -e '' >/dev/null 2>&1; then
  node_flags="--no-warnings --experimental-strip-types"
fi
echo
if [ -n "$node_flags" ]; then
  echo "### hooks module (register.ts) under node $("$node_bin" --version)"
  groups=$((groups + 1))
  # $node_flags is unquoted on purpose: it holds one or two flags.
  if ! "$node_bin" $node_flags "$here/mod_unit.mjs"; then
    failed=$((failed + 1))
  fi
else
  echo "### hooks module (register.ts): skipped, needs Node 22.6 or later (set DESKCHAP_TEST_NODE)"
fi

echo
if [ "$ran" -eq 0 ]; then
  echo "run.sh: none of these shells was found: $shells" >&2
  exit 2
fi
if [ "$failed" -ne 0 ]; then
  echo "FAILED: $failed of $groups groups"
  exit 1
fi
echo "all $groups groups passed"
