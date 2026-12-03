# Deploying

The gateway is one binary and a MariaDB or MySQL database. The container image is built from the `Dockerfile` in the repository.

## Environment

```sh
GATEWAY_ENCRYPTION_KEY=$(openssl rand -hex 32)
GATEWAY_ADMIN_TOKEN=$(openssl rand -hex 24)
DATABASE_URL=mysql://gateway:password@db/gateway
GATEWAY_PUBLIC_URL=https://pay.example.com
GATEWAY_LISTEN=0.0.0.0:8080
```

`GATEWAY_ENCRYPTION_KEY` seals provider credentials and webhook secrets in the database. Keep a copy offline and separate from database backups. If every copy is lost those secrets cannot be read and must be entered again. The variables `DATABASE_URL`, `GATEWAY_ENCRYPTION_KEY`, `GATEWAY_ADMIN_TOKEN` and `METRICS_TOKEN` also accept a `_FILE` variant that names a mounted secret file.

All variables are validated at start and every problem is reported at once with exit code 2. The full table is in `docs/reference.md` in the repository.

`GATEWAY_ALLOW_MOCK` is for tests only. Never set it in production.

## Console sessions

Console sessions expire after 14 days, and after `GATEWAY_SESSION_IDLE_HOURS` hours without use (default 72, `0` turns the idle limit off). An account holds at most 10 sessions: the 11th sign in removes the oldest. Turning two factor on or off, or regenerating recovery codes, signs out every other session, like a password change. Users list and revoke their sessions under Account, Signed in devices.

## Open sign up

By default accounts are created only from operator invites. Set `GATEWAY_OPEN_SIGNUP=1` to let anyone create an account from the console sign up page. The visitor enters an email address, receives a link that works once and expires in 1 hour, and chooses a password. The link proves the address, so the account is marked verified. The response to a request is the same whether or not the address already has an account, and an existing owner is never mailed a link.

The gateway refuses to start with open sign up on and no `SMTP_URL`, because links could not be sent. Requests are rate limited per IP (`RATE_SIGNUP_IP`) and per address (`RATE_RESET_EMAIL`). With `GATEWAY_TERMS_VERSION` set, the sign up page asks for acceptance. New accounts get one project in test mode with the usual low limits. The Accounts page shows whether each account came from an invite or from self serve sign up and whether it is verified, and an operator can disable any account.

The landing page sentence about pricing is static and covers both cases: it offers sign up where it is open and an invite where it is not. It does not change with the flag.

## Database

Create an empty database and a user with full rights on it. Migrations run on start and are forward only. Use MariaDB 11.4 or a compatible MySQL. Size the pool with `DB_MAX_CONNECTIONS` (default 10) across all replicas.

## Ingress

Put a TLS terminating proxy in front and forward to `GATEWAY_LISTEN`. Requirements:

- The proxy must append the client address to `X-Forwarded-For`. The gateway trusts the last hop for rate limiting, so a proxy that passes a client supplied header through unchanged weakens the limits.
- `GATEWAY_PUBLIC_URL` must be the public https address. It is used for pay pages and for provider webhook URLs.
- Allow server sent events on `/pay/{id}/events` (no response buffering).
- Rate limits are tunable with `RATE_*` variables, for example `RATE_API_KEY=200:50` for a busy project or a load test. Each takes `burst:refill` (refill per second, or `n/seconds`) and the gateway refuses to start on a bad value. Wrong tokens on `/admin/*` and `/metrics` are throttled per IP (`RATE_ADMIN_IP`), and each client IP may hold at most `RATE_SSE_PER_IP` (8) open pay page streams, each payment `RATE_SSE_PER_PAYMENT` (32). The full list is in `docs/reference.md`.
- Route `/health` to liveness probes and `/ready` to readiness probes.

## One worker, many replicas

Every replica serves the API. Background work (provider watchers, the expiry sweep, the webhook sender, reconciliation and payouts) runs only on the replica holding the `workers` lease in the `worker_lease` table. The lease is renewed every third of `LEASE_TTL_SECS` (default 30) and taken over after it expires, so a rolling deploy with several replicas is safe. Never run two gateways against one database with different encryption keys.

On SIGTERM the process stops accepting, finishes in-flight requests and settlements, releases the lease and exits. Give the pod at least `SHUTDOWN_GRACE_SECS` (default 25) plus a margin.

## First account

Create the first operator with the admin token, then use the console:

```sh
curl -X POST "$GW/admin/invites" \
  -H "Authorization: Bearer $GATEWAY_ADMIN_TOKEN" -H "Content-Type: application/json" \
  -d '{"email":"you@example.com","operator":true}'
```

Open the returned `invite_url`, choose a password and enrol two factor authentication. Set `GATEWAY_OPERATOR_2FA_GRACE=1` only while bootstrapping.

## Pay page checks

`web/scripts/e2e/` holds a Playwright and axe-core run for the pay page, written in TypeScript and run by bun. It starts a gateway on a fresh database with the mock provider and scans the page in light, dark and 360 px layouts for serious accessibility problems, horizontal scroll and small tap targets. Run `bun install` in `web/`, build the binary, then:

```sh
TEST_DATABASE_URL=mysql://root:test@127.0.0.1:33907/ CHROME=/usr/bin/google-chrome bun scripts/e2e/pay.ts
```
