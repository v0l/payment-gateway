# payment-gateway

A self contained payment gateway. Apps ask it to collect money (Lightning, on-chain Bitcoin, cards, bank, PayPal) and it tells them when it is paid, with optional custody and payouts. App logic such as subscriptions and credit stays in the app.

- Documentation, quickstarts and the operator guide: the gateway serves them at `/`, `/guide/` and `/operator/`. The sources are in [docs-site/](docs-site/). The pages are prerendered from the markdown by the Vite app in [web/](web/): run `bun run build` there.
- API reference: `/docs`, generated from `GET /v1/openapi.json`.
- Full configuration table, endpoints and operations notes: [docs/reference.md](docs/reference.md). Rate limits are tunable with `RATE_*` variables (for example `RATE_API_KEY=3:1`), listed there.
- Design: [DESIGN.md](DESIGN.md). API changes: [docs/CHANGELOG.md](docs/CHANGELOG.md).

## Run

```
GATEWAY_ENCRYPTION_KEY=$(openssl rand -hex 32)
GATEWAY_ADMIN_TOKEN=$(openssl rand -hex 24)
DATABASE_URL=mysql://user:pass@host/gateway
GATEWAY_PUBLIC_URL=https://pay.example.com
cargo run --release
```

Console sessions last 14 days, are capped at 10 per account (a new sign in beyond that removes the oldest), and are signed out after `GATEWAY_SESSION_IDLE_HOURS` hours without use (default 72, `0` turns the idle limit off). Users see and revoke their devices under Account, Signed in devices.

## Test

```
docker run -d --name pgw-test-db -e MARIADB_ROOT_PASSWORD=test -p 127.0.0.1:33907:3306 mariadb:11.4
export TEST_DATABASE_URL=mysql://root:test@127.0.0.1:33907/
CARGO_BUILD_JOBS=2 cargo test
```
