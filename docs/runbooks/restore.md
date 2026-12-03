# Backup and restore

## Back up

`scripts/backup.sh` dumps the gateway database with `mariadb-dump --single-transaction` (a consistent snapshot, no table locks) either to a restic repository or to a gzip file.

```
DB_NAME=gateway DB_HOST=db DB_USER=backup DB_PASSWORD=... BACKUP_DIR=/backups BACKUP_KEEP=28 scripts/backup.sh
DB_NAME=gateway ... RESTIC_REPOSITORY=s3:... RESTIC_PASSWORD=... scripts/backup.sh
```

A CronJob proposal is in `deploy/backup-cronjob.yaml` with its image in `deploy/Dockerfile.backup`. Nothing is applied by this repo.

The dump contains sealed values as ciphertext. It is useless without the encryption key that sealed them, and the key must not be stored with the backup.

## Restore drill

The drill runs from the backup image, which copies `payment-gateway` from the gateway image. Pass the commit tag that prod runs (the deploy script pushes `:<commit>`, there is no `:prod` tag). Without `GATEWAY_IMAGE` the script uses the short sha of HEAD. The dry run prints the resolved image:

```
GATEWAY_IMAGE=registry.v0l.io/payment-gateway:bdd51e1 scripts/prod/build-backup-image.sh
GATEWAY_IMAGE=registry.v0l.io/payment-gateway:bdd51e1 scripts/prod/build-backup-image.sh --apply
```

Run monthly and after every rotation. Never restore over the live database.

```
RESTORE_OVERWRITE=1 DB_HOST=... DB_USER=... DB_PASSWORD=... \
GATEWAY_BIN=payment-gateway GATEWAY_ENCRYPTION_KEYS=... \
scripts/restore.sh /backups/gateway-<stamp>.sql.gz gateway_drill
```

For restic use `restic:latest` and set `DB_SOURCE_NAME=gateway`. With `GATEWAY_BIN` set, the script runs `payment-gateway check-integrity` on the result. With `RESTORE_REQUIRE_INTEGRITY=1` (set in the prod drill Job) it refuses to run without `GATEWAY_BIN` and an encryption key, prints table and migration counts, and exits non-zero on any finding or unreadable sealed value. It checks that paid payments have a paid attempt, refunds do not exceed the paid amount, nothing is orphaned, and every sealed value opens with the configured keys. Drop the scratch database afterwards. The automated version of this drill is `restore_drill_*` in `tests/ops.rs`.

## Freshness reporting

Set `GATEWAY_URL` and `GATEWAY_ADMIN_TOKEN` on the backup CronJob and the drill Job. `backup.sh` and `restore.sh` then post an `ok` or `failed` run to `POST /admin/ops-runs` on exit (kind `backup` or `restore_drill`, with the dump size for backups). The gateway exports `gateway_last_backup_timestamp_seconds`, `gateway_last_backup_size_bytes`, `gateway_last_restore_drill_timestamp_seconds` and `gateway_ops_run_failures{kind}`. If the last good backup is older than `BACKUP_MAX_AGE_HOURS` (default 36) the operator console shows a banner and operators get one mail a day. When that fires, check the CronJob (`kubectl get jobs`, its logs) before anything else, then take a manual backup with `scripts/backup.sh`. After a drill, confirm the restore drill timestamp moved.

## Disaster recovery

1. Stop the gateway. Do not run two replicas against one database.
2. Provision a database and restore the newest good backup into it: `scripts/restore.sh <dump> gateway`.
3. Set `GATEWAY_ENCRYPTION_KEYS` from escrow. The list must include the key id the restored values carry (`payment-gateway check-integrity` reports unreadable values).
4. Run `payment-gateway check-integrity`, then start the gateway.
5. Payments paid between the backup and the failure are missing. On start the provider watchers resume from their cursors and reconcile pending attempts. Reconcile paid events against the provider dashboards (Stripe, Revolut, LND invoices) and replay webhooks with `POST /admin/deliveries/{id}/replay` or by creating them from the provider side.
6. Take a fresh backup.

## Lost encryption key

Provider configs and webhook secrets are unrecoverable. Payments, attempts, refunds and receipts stay readable. Recreate each project's provider credentials and webhook secret through the console or admin API.
