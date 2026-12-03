# Monitoring and alerts

## Endpoints

- `GET /health`: liveness, always cheap.
- `GET /ready`: readiness, checks the database.
- `GET /metrics`: Prometheus text. Send `Authorization: Bearer` with the admin token or `METRICS_TOKEN`.
- `GET /status`: operator status as JSON, or HTML with `Accept: text/html`, with the admin token. Shows the version, uptime, database state, the lease holder and the webhook backlog.

Logs are one JSON object per line with `ts`, `level`, `msg`, `request_id` and `tenant_id`. Send `x-request-id` and it is echoed back. Secrets are redacted and webhook bodies are never logged.

## Metrics

`gateway_http_requests_total`, `gateway_http_request_duration_seconds`, `gateway_settlements_total`, `gateway_settlement_duration_seconds`, `gateway_webhook_deliveries_total{outcome}`, `gateway_webhook_pending`, `gateway_webhook_oldest_pending_age_seconds`, `gateway_provider_calls_total{method,op,outcome}`, `gateway_provider_call_duration_seconds`, `gateway_watcher_up{provider}`, `gateway_leader` and `gateway_db_pool_connections{state}`.

## Suggested alerts

| Alert | Condition | Why |
| --- | --- | --- |
| No leader | `sum(gateway_leader) == 0` for 2 minutes | Nothing settles or delivers without the worker lease. |
| Two leaders | `sum(gateway_leader) > 1` for 2 minutes | Lease problem, check the database clock. |
| Watcher down | `gateway_watcher_up == 0` for 5 minutes | A provider's settlement stream is not running. |
| Webhook backlog | `gateway_webhook_oldest_pending_age_seconds > 900` | Customers are not being told about payments. |
| Provider errors | rising `gateway_provider_calls_total{outcome="error"}` | A provider or credential is failing. |
| Not ready | `/ready` failing for 1 minute | Database unreachable. |
| Pool exhausted | `gateway_db_pool_connections{state="idle"} == 0` for 5 minutes | Raise `DB_MAX_CONNECTIONS` or find the slow query. |
| Backup stale | `time() - gateway_last_backup_timestamp_seconds > 129600` | No good backup for 36 hours. The CronJob may be failing silently. |
| Backup never reported | `absent(gateway_last_backup_timestamp_seconds)` for 1 day | No backup has been recorded since the gateway was set up to receive them. |
| Backup shrank | `gateway_last_backup_size_bytes < 0.5 * avg_over_time(gateway_last_backup_size_bytes[7d])` | The dump may be truncated or the wrong database. |
| Backup run failing | `gateway_ops_run_failures{kind="backup"} > 0` | A backup run failed in the last 7 days. |
| Restore drill overdue | `time() - gateway_last_restore_drill_timestamp_seconds > 3024000` or `absent(gateway_last_restore_drill_timestamp_seconds)` | The monthly drill has not passed in 35 days. |
| Restore drill failing | `gateway_ops_run_failures{kind="restore_drill"} > 0` | A drill failed in the last 7 days. |

## Backup freshness

`scripts/backup.sh` and `scripts/restore.sh` report each run to `POST /admin/ops-runs` when `GATEWAY_URL` and `GATEWAY_ADMIN_TOKEN` are set, and skip silently otherwise. The gateway exposes `gateway_last_backup_timestamp_seconds`, `gateway_last_backup_size_bytes`, `gateway_last_restore_drill_timestamp_seconds` and `gateway_ops_run_failures{kind}` (failed runs in the last 7 days, kind `backup` or `restore_drill`). The timestamp gauges appear after the first good run.

When the last good backup is older than `BACKUP_MAX_AGE_HOURS` (default 36), or backups have been reported but none succeeded, the console shows a banner, the treasury page lists a stuck item, and operators get one mail per day. See [Backups and key rotation](/operator/backups).

Check the exact label values on your own `/metrics` output before pasting these into a rule file.
