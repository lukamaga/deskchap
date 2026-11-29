#!/bin/sh
# Deskchap hook: send a hook event to the Deskchap app.
#
# Claude Code gives the hook its event JSON on stdin. The app reads only
# hook_event_name, session_id, cwd, notification_type and the error kind of
# StopFailure, so only those fields are posted. Prompts, tool input, error
# details, messages and the rest stay here. The app's token header from
# ~/.deskchap/hook-header goes along.
#
# Prints nothing and always exits 0. If curl is missing or the app is not
# running, the event is dropped.

# The app sets DESKCHAP_OFF for its own review runs: no file reads, no requests.
if [ -n "${DESKCHAP_OFF:-}" ]; then
  exit 0
fi

# Runs without a terminal (claude -p, the Agent SDK) are not shown by the pet.
case "${CLAUDE_CODE_ENTRYPOINT:-}" in sdk*) exit 0 ;; esac

base="${DESKCHAP_URL:-http://127.0.0.1:47823}"
base="${base%/}"

# Only the app on this machine gets the token: with a DESKCHAP_URL that is not
# http on 127.0.0.1, localhost or [::1] with a port, nothing is sent.
case "$base" in
  http://127.0.0.1:*) port="${base#http://127.0.0.1:}" ;;
  http://localhost:*) port="${base#http://localhost:}" ;;
  "http://[::1]:"*) port="${base#"http://[::1]:"}" ;;
  *) port="" ;;
esac
case "$port" in
  '' | *[!0-9]*) exit 0 ;;
esac

command -v curl >/dev/null 2>&1 || exit 0

# The fields as a JSON object, values copied as they are. Claude Code writes
# top-level fields before nested ones, and a key pattern cannot occur inside a
# JSON string (its quotes are escaped), so the leftmost match of each key is
# the top-level field. error is sent only for StopFailure, and only as a kind
# such as rate_limit: 1 to 40 lowercase letters or _.
fields() {
  LC_ALL=C awk '
    { s = s " " $0 }
    END {
      out = ""
      event = ""
      n = split("hook_event_name session_id cwd notification_type error", keys, " ")
      for (i = 1; i <= n; i++) {
        if (keys[i] == "error" && event != "\"StopFailure\"") continue
        if (match(s, "\"" keys[i] "\"[ \t\r]*:[ \t\r]*\"([^\"\\\\]|\\\\.)*\"")) {
          v = substr(s, RSTART, RLENGTH)
          sub(/^"[a-z_]*"[ \t\r]*:[ \t\r]*/, "", v)
          if (keys[i] == "hook_event_name") event = v
          if (keys[i] == "error" && (v !~ /^"[a-z_]+"$/ || length(v) > 42)) continue
          out = out (out == "" ? "" : ",") "\"" keys[i] "\":" v
        }
      }
      printf "{%s}", out
    }'
}

# The token header file, as a path curl can open. Windows curl needs a Windows
# path, and the app writes the file in the Windows profile folder.
header_file() {
  case "$(uname -s 2>/dev/null)" in
    MINGW* | MSYS* | CYGWIN*)
      f="${USERPROFILE:-$HOME}/.deskchap/hook-header"
      if command -v cygpath >/dev/null 2>&1; then
        f="$(cygpath -m "$f")"
      fi
      ;;
    *) f="$HOME/.deskchap/hook-header" ;;
  esac
  if [ -f "$f" ]; then
    printf '%s\n' "$f"
  fi
}

# curl reads the header from the file, so the token never shows in ps.
hdr="$(header_file)"
if [ -n "$hdr" ]; then
  set -- -H "@$hdr"
else
  set --
fi

# -q ignores ~/.curlrc, --noproxy keeps loopback traffic away from proxies.
fields | curl -q -s -o /dev/null --noproxy '*' --max-time 2 \
  -X POST -H 'Content-Type: application/json' "$@" \
  --data-binary @- "$base/hook" >/dev/null 2>&1

exit 0
