# Webhooks

The gateway sends an HTTP `POST` with a JSON body to each of the project's webhook endpoints. Create endpoints, choose which events each receives and send test events in the console.

```json
{
  "id": "evt_...",
  "type": "payment.paid",
  "created": 1767225600,
  "data": {"payment": {"id": "...", "status": "paid", "reference": "order-1"}, "detail": {}}
}
```

Withdrawal events carry `data.withdrawal` instead of `data.payment`. Subscription events carry `data.subscription` and `data.payment`, which is null when there is no payment. See [subscriptions](/guide/subscriptions).

## Headers

- `X-Gateway-Event-Id`: the event id. Deduplicate on it, deliveries are at least once.
- `X-Gateway-Signature`: `t=<unix seconds>,v1=<hex>` where `v1` is `HMAC-SHA256(secret, "{t}.{body}")` over the raw request body. During a secret rotation overlap the header holds two `v1` values.

## Events

`payment.paid`, `payment.expired`, `payment.cancelled`, `payment.late_payment`, `payment.disputed`, `payment.dispute_closed`, `attempt.failed`, `attempt.received`, `refund.completed`, `refund.failed`, `withdrawal.requested`, `withdrawal.completed`, `withdrawal.paid`, `withdrawal.failed`, `subscription.created`, `invoice.paid`, `invoice.failed`, `invoice.payment_required`, `subscription.past_due`, `subscription.cancelled`, `subscription.paused`, `subscription.resumed`, `subscription.updated`, `platform.invoice.created`, `platform.invoice.paid`, `platform.invoice.past_due`, `platform.invoice.waived`. `payment.disputed` fires when a card or PayPal dispute opens and `payment.dispute_closed` when it is decided. The payment carries `disputed` and `dispute_status` (`open`, `won` or `lost`). Ignore event types you do not know, new ones can be added.

`attempt.received` fires once per on-chain output when a deposit is first seen and not yet confirmed, for `onchain` and `fixedfloat` attempts. `data.detail` has `attempt_id`, `method`, `txid`, `reference` (`txid:vout`), and `amount` (msats seen). The payment stays pending. When the deposit confirms and covers the amount, `payment.paid` follows unchanged. A deposit that is already confirmed when first seen sends only `payment.paid`. A swap shows up here when its payout reaches your receiving address.

## Delivery and retries

Answer with any 2xx status to accept. Anything else, or a timeout, is retried with growing delays for three days, always with the same event id. After that the delivery is abandoned and an operator can replay it. You can also pull the same events from `GET /v1/events`, or poll `GET /v1/payments/{id}`.

## Rotating a secret

Rotating a signing secret in the console asks how many minutes the old secret should keep working, from 0 to 1440, with 60 as the default. During that window every delivery carries two signatures, signed with the new and the old secret:

```
X-Gateway-Signature: t=1767225600,v1=<new>,v1=<old>
```

A receiver that still has only the old secret verifies the old signature, and one that already has the new secret verifies the new one, so queued retries and in flight events keep verifying while you deploy. After the window only the new signature is sent. A value of 0 replaces the secret at once. Rotating again inside the window drops the oldest secret. The previous secret is never shown again. The client libraries accept a single secret or a list of secrets, so during a rotation pass both.

## Verifying a signature

Verify against the raw body, not a re-serialised copy. Reject timestamps more than five minutes from now, and compare in constant time. The header can hold more than one `v1` value, and a signature is valid when any of them matches any secret you hold.

The JavaScript (`clients/js`), Rust (`clients/rust`) and Python (`clients/python`) client libraries in `clients/` ship a `verifyWebhook` helper, so you can use one of them instead of the samples below.

### JavaScript (Node)

@include samples/verify.js js

### Python

@include samples/verify.py python

### Rust

The Rust sample needs the `hmac`, `sha2` and `hex` crates.

@include samples/verify.rs rust
