#!/usr/bin/env bash
set -u

kind="${1:-}"
status="${2:-}"
size="${3:-}"
detail="${4:-}"
started="${5:-}"

[ -n "${GATEWAY_URL:-}" ] && [ -n "${GATEWAY_ADMIN_TOKEN:-}" ] || exit 0
command -v curl >/dev/null 2>&1 || exit 0

json_escape() {
    local s="$1"
    s="${s//\\/\\\\}"
    s="${s//\"/\\\"}"
    s="${s//$'\n'/ }"
    s="${s//$'\r'/ }"
    s="${s//$'\t'/ }"
    printf '%s' "$s"
}

detail="${detail//${GATEWAY_ADMIN_TOKEN}/[redacted]}"
detail="${detail//${MYSQL_PWD:-__none__}/[redacted]}"
detail="${detail:0:200}"

body="{\"kind\":\"$(json_escape "$kind")\",\"status\":\"$(json_escape "$status")\",\"detail\":\"$(json_escape "$detail")\""
[ -n "$size" ] && body="$body,\"size_bytes\":$size"
[ -n "$started" ] && body="$body,\"started\":\"$started\""
body="$body}"

umask 077
conf="$(mktemp "${TMPDIR:-/tmp}/report-run-XXXXXX")" || exit 0
trap 'rm -f "$conf"' EXIT
printf 'header = "Authorization: Bearer %s"\n' "$GATEWAY_ADMIN_TOKEN" > "$conf"

curl -sS --max-time 15 -o /dev/null --config "$conf" \
    -H "Content-Type: application/json" \
    --data "$body" \
    "${GATEWAY_URL%/}/admin/ops-runs" >/dev/null 2>&1 || true
exit 0
