#!/bin/sh
# Deskchap hook for SessionStart: make sure the Deskchap app runs and pass it
# the plugin settings from /config.
#
# 1. If /health answers, post the settings and exit.
# 2. Otherwise launch the installed app.
# 3. If no app is installed, download the release asset for this system,
#    check it against SHA256SUMS, install it and launch it. At most one
#    download attempt per hour, and one at a time.
# 4. Wait up to 5 seconds for /health, then post the settings.
#
# Runs under /bin/sh on macOS and under Git Bash on Windows. Prints nothing,
# always exits 0, and never reads stdin, so emit.sh can read the hook input
# after it.

# The app sets DESKCHAP_OFF for its own review runs: no file reads, no
# requests, no launch and no download.
if [ -n "${DESKCHAP_OFF:-}" ]; then
  exit 0
fi

# Runs without a terminal (claude -p, the Agent SDK) are not shown by the pet,
# so they need no app: nothing is launched, downloaded or posted for them.
case "${CLAUDE_CODE_ENTRYPOINT:-}" in sdk*) exit 0 ;; esac

exec </dev/null >/dev/null 2>&1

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
release_url="https://github.com/lukamaga/deskchap/releases/latest/download"

command -v curl >/dev/null 2>&1 || exit 0

case "$(uname -s 2>/dev/null)" in
  Darwin) os=macos ;;
  MINGW* | MSYS* | CYGWIN*) os=windows ;;
  *) os=other ;;
esac

# Windows paths (C:\Users\me) become paths Git Bash can use (/c/Users/me).
unix_path() {
  if [ "$os" != windows ]; then
    printf '%s\n' "$1"
  elif command -v cygpath >/dev/null 2>&1; then
    cygpath -u "$1"
  else
    printf '%s\n' "$1" | tr '\\' '/'
  fi
}

win_path() {
  if command -v cygpath >/dev/null 2>&1; then
    cygpath -w "$1"
  else
    printf '%s\n' "$1"
  fi
}

# Loopback requests: ignore ~/.curlrc and any proxy settings.
local_curl() {
  curl -q -s --noproxy '*' "$@"
}

healthy() {
  local_curl --max-time 1 "$base/health" | grep -q '"name" *: *"deskchap"'
}

# The app's token header file (see emit.sh), as a path curl can open.
header_file() {
  if [ "$os" = windows ]; then
    f="${USERPROFILE:-$HOME}/.deskchap/hook-header"
    if command -v cygpath >/dev/null 2>&1; then
      f="$(cygpath -m "$f")"
    fi
  else
    f="$HOME/.deskchap/hook-header"
  fi
  if [ -f "$f" ]; then
    printf '%s\n' "$f"
  fi
}

# Body of a JSON string: drop control characters, escape \ and ".
json_escape() {
  printf '%s' "$1" | LC_ALL=C tr -d '\000-\037' | LC_ALL=C sed -e 's/\\/\\\\/g' -e 's/"/\\"/g'
}

# Claude Code exports each userConfig value as CLAUDE_PLUGIN_OPTION_<KEY>.
post_config() {
  json=""
  if [ -n "${CLAUDE_PLUGIN_OPTION_PET+x}" ]; then
    json="$json,\"pet\":\"$(json_escape "$CLAUDE_PLUGIN_OPTION_PET")\""
  fi
  size="${CLAUDE_PLUGIN_OPTION_SIZE:-}"
  case "$size" in
    '' | *[!0-9.]* | *.*.* | .*) ;;
    *)
      size="${size%%.*}"
      while :; do
        case "$size" in
          0?*) size="${size#0}" ;;
          *) break ;;
        esac
      done
      json="$json,\"size\":$size"
      ;;
  esac
  if [ -n "${CLAUDE_PLUGIN_OPTION_SHOW+x}" ]; then
    json="$json,\"show\":\"$(json_escape "$CLAUDE_PLUGIN_OPTION_SHOW")\""
  fi
  json="{${json#,}}"
  hdr="$(header_file)"
  if [ -n "$hdr" ]; then
    set -- -H "@$hdr"
  else
    set --
  fi
  printf '%s' "$json" | local_curl -o /dev/null --max-time 2 -X POST \
    -H 'Content-Type: application/json' "$@" --data-binary @- "$base/config"
}

windows_local_dir() {
  if [ -n "${LOCALAPPDATA:-}" ]; then
    unix_path "$LOCALAPPDATA"
  else
    printf '%s/AppData/Local\n' "$HOME"
  fi
}

# Where a download is installed. The NSIS setup uses $LOCALAPPDATA/Deskchap.
windows_install_dir() {
  printf '%s/Programs/Deskchap\n' "$(windows_local_dir)"
}

# Sets $app to the installed app, or returns 1.
find_app() {
  if [ -n "${DESKCHAP_APP:-}" ]; then
    app="$(unix_path "$DESKCHAP_APP")"
    [ -e "$app" ]
    return
  fi
  case "$os" in
    macos)
      for app in "$HOME/Applications/Deskchap.app" "/Applications/Deskchap.app"; do
        [ -d "$app" ] && return 0
      done
      ;;
    windows)
      for app in "$(windows_local_dir)/Deskchap/Deskchap.exe" "$(windows_install_dir)/Deskchap.exe"; do
        [ -f "$app" ] && return 0
      done
      ;;
  esac
  return 1
}

launch() {
  # The app reads CLAUDE_CONFIG_DIR once to find the session registry. Started
  # from here it would keep this session's value; started by open, at login
  # or by hand it does not get it. Make every start the same.
  unset CLAUDE_CONFIG_DIR
  case "$os" in
    macos)
      if [ -d "$1" ]; then
        open -g "$1"
      else
        nohup "$1" >/dev/null 2>&1 &
      fi
      ;;
    windows)
      # Same as 'cmd //c start' with Git Bash argument conversion turned
      # off, so it also works when MSYS_NO_PATHCONV is set.
      MSYS_NO_PATHCONV=1 MSYS2_ARG_CONV_EXCL='*' cmd /c start "" "$(win_path "$1")"
      ;;
    *)
      [ -x "$1" ] && nohup "$1" >/dev/null 2>&1 &
      ;;
  esac
}

sha256_of() {
  if [ "$os" = macos ] && command -v shasum >/dev/null 2>&1; then
    shasum -a 256 "$1"
  elif command -v sha256sum >/dev/null 2>&1; then
    sha256sum "$1"
  elif command -v shasum >/dev/null 2>&1; then
    shasum -a 256 "$1"
  fi | awk '{ h = $1; sub(/^\\/, "", h); print tolower(h); exit }'
}

fetch() {
  curl -fsSL --proto '=https' --proto-redir '=https' --connect-timeout 15 \
    --max-time 600 -o "$tmp/$1" "$release_url/$1"
}

# Downloads, checks and installs the release. Sets $app, or returns 1.
download_and_install() {
  case "$os" in
    macos) asset="Deskchap-macos-universal.app.tar.gz" ;;
    windows) asset="Deskchap-windows-x64.exe" ;;
    *) return 1 ;;
  esac

  data="$(unix_path "${CLAUDE_PLUGIN_DATA:-$HOME/.deskchap}")"
  data="${data%/}"
  mkdir -p "$data" || return 1

  # One attempt at a time: sessions that start together would delete each
  # other's download and move one app into the other. mkdir is atomic. A lock
  # older than an hour was left by a run that was killed.
  lock="$data/install.lock"
  if ! mkdir "$lock" 2>/dev/null; then
    [ -n "$(find "$lock" -maxdepth 0 -mmin +60 2>/dev/null)" ] || return 1
    rm -rf "$lock"
    mkdir "$lock" 2>/dev/null || return 1
  fi
  # The lock and the temporary folder are removed right after the attempt,
  # not by an EXIT trap: some shells also run that trap when a command
  # substitution's subshell exits, which would drop the lock too early.
  tmp=""
  trap 'rm -rf "$lock" ${tmp:+"$tmp"}; exit 0' HUP INT TERM
  install_locked
  rc=$?
  rm -rf "$lock" ${tmp:+"$tmp"}
  trap - HUP INT TERM
  return $rc
}

# The part of download_and_install that runs while this session holds the lock.
install_locked() {
  # Another session may have installed the app while this one was on its way
  # to the lock. Then use that one instead of downloading again.
  if find_app; then
    return 0
  fi

  # One attempt per hour, counted from the start of the last attempt.
  stamp="$data/last-download-attempt"
  now="$(date +%s)"
  last="$(cat "$stamp" 2>/dev/null)"
  case "$last" in '' | *[!0-9]*) last=0 ;; esac
  if [ "$last" -le "$now" ] && [ $((now - last)) -lt 3600 ]; then
    return 1
  fi
  printf '%s\n' "$now" >"$stamp" || return 1

  # Leftovers of an attempt that was killed are at least an hour old.
  rm -rf "$data"/download.*
  tmp="$data/download.$$"
  mkdir "$tmp" || return 1

  fetch "$asset" || return 1
  fetch SHA256SUMS || return 1

  expected="$(tr -d '\r' <"$tmp/SHA256SUMS" | awk -v f="$asset" '
    { n = $2; sub(/^\*/, "", n); if (n == f) { print tolower($1); exit } }')"
  case "$expected" in '' | *[!0-9a-f]*) return 1 ;; esac
  [ "${#expected}" -eq 64 ] || return 1
  [ "$(sha256_of "$tmp/$asset")" = "$expected" ] || return 1

  case "$os" in
    macos)
      mkdir "$tmp/x" || return 1
      tar -xzf "$tmp/$asset" -C "$tmp/x" || return 1
      src=""
      for d in "$tmp/x"/*.app; do
        if [ -d "$d" ]; then
          src="$d"
          break
        fi
      done
      [ -n "$src" ] || return 1
      app="$HOME/Applications/Deskchap.app"
      mkdir -p "$HOME/Applications" || return 1
      ;;
    windows)
      src="$tmp/$asset"
      dir="$(windows_install_dir)"
      app="$dir/Deskchap.exe"
      mkdir -p "$dir" || return 1
      ;;
  esac
  # Another session may have installed it in the meantime.
  [ -e "$app" ] || mv "$src" "$app" || return 1
  return 0
}

# Step 1.
if healthy; then
  post_config
  exit 0
fi

# Steps 2 and 3.
app=""
if find_app; then
  launch "$app"
elif [ -z "${DESKCHAP_APP:-}" ] && [ -z "${DESKCHAP_NO_DOWNLOAD+x}" ] && download_and_install; then
  launch "$app"
else
  exit 0
fi

# Step 4.
end=$(($(date +%s) + 5))
while :; do
  sleep 0.5 2>/dev/null || sleep 1
  if healthy; then
    post_config
    break
  fi
  [ "$(date +%s)" -ge "$end" ] && break
done
exit 0
