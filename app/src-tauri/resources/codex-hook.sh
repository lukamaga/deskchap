#!/bin/sh
# Deskchap hook for Codex: send a Codex hook event to the Deskchap app.
#
# The app writes this file to ~/.deskchap/codex-hook.sh when "Watch Codex
# sessions" is turned on, and Codex runs it for its hook events. Codex gives
# the hook its event JSON on stdin. Only hook_event_name, session_id, cwd and
# the status of PostModelRequest are posted, with "agent":"codex". Prompts,
# tool input and messages stay here. The app's token header from
# ~/.deskchap/hook-header goes along.
#
# Prints nothing and always exits 0. If curl is missing or the app is not
# running, the event is dropped.

# The app sets DESKCHAP_OFF for its own review runs: no file reads, no
# requests. The input is still read, so Codex can write all of it.
if [ -n "${DESKCHAP_OFF:-}" ]; then
  cat >/dev/null 2>&1
  exit 0
fi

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
  '' | *[!0-9]*)
    cat >/dev/null 2>&1
    exit 0
    ;;
esac

command -v curl >/dev/null 2>&1 || exit 0

# The fields as a JSON object. Each value is copied as the JSON string it is
# in the input, so its escapes stay valid. Codex writes session_id,
# transcript_path, cwd and hook_event_name before any nested object, and a key
# pattern cannot occur inside a JSON string (its quotes are escaped), so the
# leftmost match of each key is the top-level field. Only PostModelRequest
# has a top-level status; other events may have one inside tool input.
fields() {
  LC_ALL=C awk '
    { s = s " " $0 }
    END {
      out = ""
      event = ""
      n = split("hook_event_name session_id cwd status", keys, " ")
      for (i = 1; i <= n; i++) {
        if (keys[i] == "status" && event != "\"PostModelRequest\"") continue
        if (match(s, "\"" keys[i] "\"[ \t\r]*:[ \t\r]*\"([^\"\\\\]|\\\\.)*\"")) {
          v = substr(s, RSTART, RLENGTH)
          sub(/^"[a-z_]*"[ \t\r]*:[ \t\r]*/, "", v)
          if (keys[i] == "hook_event_name") event = v
          out = out "\"" keys[i] "\":" v ","
        }
      }
      printf "{%s\"agent\":\"codex\"}", out
    }'
}

# curl reads the header from the file, so the token never shows in ps.
hdr="$HOME/.deskchap/hook-header"
if [ -f "$hdr" ]; then
  set -- -H "@$hdr"
else
  set --
fi

# -q ignores ~/.curlrc, --noproxy keeps loopback traffic away from proxies.
fields | curl -q -s -o /dev/null --noproxy '*' --max-time 2 \
  -X POST -H 'Content-Type: application/json' "$@" \
  --data-binary @- "$base/hook" >/dev/null 2>&1

exit 0
