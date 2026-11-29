# Deskchap hook for Codex on Windows: send a Codex hook event to the Deskchap app.
#
# The app writes this file to ~/.deskchap/codex-hook.ps1 when "Watch Codex
# sessions" is turned on, and Codex runs it for its hook events through
# cmd.exe and powershell.exe -File. Codex gives the hook its event JSON on
# stdin. Only hook_event_name, session_id, cwd and the status of
# PostModelRequest are posted, with "agent":"codex". Prompts, tool input and
# messages stay here. The token header from hook-header, next to this file,
# goes along.
#
# It does what codex-hook.sh does on macOS and Linux. It prints nothing and
# always exits 0. If the app is not running, the event is dropped.

# The app sets DESKCHAP_OFF for its own review runs: no file reads, no
# requests. The input is still read, so Codex can write all of it.
if ($env:DESKCHAP_OFF) {
    try { [Console]::OpenStandardInput().CopyTo([System.IO.Stream]::Null) } catch {}
    exit 0
}

$ErrorActionPreference = 'Stop'
# No progress records on stderr.
$ProgressPreference = 'SilentlyContinue'
try {
    $base = 'http://127.0.0.1:47823'
    if ($env:DESKCHAP_URL) { $base = $env:DESKCHAP_URL.TrimEnd('/') }
    # Only the app on this machine gets the token: with a DESKCHAP_URL that is
    # not http on 127.0.0.1, localhost or [::1] with a port, nothing is sent.
    if ($base -cnotmatch '\Ahttp://(127\.0\.0\.1|localhost|\[::1\]):[0-9]+\z') {
        [Console]::OpenStandardInput().CopyTo([System.IO.Stream]::Null)
        exit 0
    }

    # The input as UTF-8 bytes: through the console code page other text
    # would change.
    $buffer = New-Object System.IO.MemoryStream
    [Console]::OpenStandardInput().CopyTo($buffer)
    $text = [System.Text.Encoding]::UTF8.GetString($buffer.ToArray())

    # The fields as a JSON object. Each value is copied as the JSON string it
    # is in the input, so its escapes stay valid. Codex writes session_id,
    # transcript_path, cwd and hook_event_name before any nested object, and a
    # key pattern cannot occur inside a JSON string (its quotes are escaped),
    # so the leftmost match of each key is the top-level field. Only
    # PostModelRequest has a top-level status; other events may have one
    # inside tool input.
    $out = ''
    $name = ''
    foreach ($key in 'hook_event_name', 'session_id', 'cwd', 'status') {
        if ($key -eq 'status' -and $name -ne '"PostModelRequest"') { continue }
        $m = [regex]::Match($text, '"' + $key + '"[ \t\r\n]*:[ \t\r\n]*("(?:[^"\\]|\\.)*")')
        if ($m.Success) {
            $value = $m.Groups[1].Value
            if ($key -eq 'hook_event_name') { $name = $value }
            $out += '"' + $key + '":' + $value + ','
        }
    }
    $body = [System.Text.Encoding]::UTF8.GetBytes('{' + $out + '"agent":"codex"}')

    $request = [System.Net.HttpWebRequest]::Create($base + '/hook')
    $request.Method = 'POST'
    $request.ContentType = 'application/json'
    # Loopback traffic never goes through a proxy, and nothing waits for a
    # 100 Continue.
    $request.Proxy = $null
    $request.ServicePoint.Expect100Continue = $false
    $request.KeepAlive = $false
    $request.Timeout = 2000
    $request.ReadWriteTimeout = 2000
    $header = Join-Path $PSScriptRoot 'hook-header'
    if (Test-Path -LiteralPath $header) {
        $field, $token = ([System.IO.File]::ReadAllText($header).Trim() -split ':', 2)
        if ($token) { $request.Headers.Add($field.Trim(), $token.Trim()) }
    }
    $request.ContentLength = $body.Length
    $stream = $request.GetRequestStream()
    $stream.Write($body, 0, $body.Length)
    $stream.Close()
    $request.GetResponse().Close()
} catch {
}
exit 0
