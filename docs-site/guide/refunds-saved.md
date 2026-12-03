# Refunds and saved methods

## Refunds

Refund a paid payment with `POST /v1/payments/{id}/refund`. The key needs the `refunds:write` scope. With no body the remaining amount is refunded. A partial refund sends `amount` in minor units of the payment currency, and several partial refunds can add up to the payment amount but not beyond it.

```sh
curl -X POST "$GW/v1/payments/$ID/refund" \
  -H "Authorization: Bearer $KEY" -H "Content-Type: application/json" \
  -d '{"amount":500,"destination":"lnbc..."}'
```

Send an `Idempotency-Key` header (1 to 128 characters) so a retried request cannot refund twice. Repeating the key with the same amount, destination and attempt returns the stored refund with status 200 and sends nothing to the provider again, even when the first attempt failed. Reusing the key with different parameters returns 409. The clients generate a key for you and reuse it across retries.

Lightning and on-chain refunds need a `destination` (an invoice or an address) because the gateway cannot know where the payer's funds should go. Card refunds go back to the card. The payment becomes `partially_refunded` and then `refunded`. A refund that the provider rejects is recorded as failed and can be retried. You receive `refund.completed` or `refund.failed`. List refunds with `GET /v1/refunds`.

A payment with an open dispute cannot be refunded by accident. The refund returns 409 with code `dispute_open` and nothing is sent to the provider. Send `"force": true` in the body to refund anyway. The audit log records `force`.

## Handling disputes

A chargeback or provider dispute leaves the payment `paid` and sets `disputed` to true and `dispute_status` to `open`. You get `payment.disputed`. Closing it sets `dispute_status` to `won` or `lost` and sends `payment.dispute_closed`.

1. On `payment.disputed`, stop fulfilment and hold anything not yet delivered.
2. Do not refund an open dispute. The provider is already reversing the money, so a refund can pay the customer twice.
3. `won` means you keep the money: resume fulfilment. `lost` means the money went back to the customer: treat the order as refunded.

Webhooks can be missed, so poll for disputes as a safety net:

```sh
curl "$GW/v1/payments?dispute_status=open" -H "Authorization: Bearer $KEY"
```

`dispute_status` accepts `open`, `won`, `lost` or `any` (ever disputed) and combines with the other filters and the cursor. Any other value returns 400 with `field` set to `dispute_status`.

## Saved methods

A customer can save a card so later payments are charged without them present.

1. Create the payment with a `customer_ref`.
2. Create the attempt with `"save_method": true`. The customer completes checkout once.
3. The saved method appears in `GET /v1/saved-methods?customer_ref=...`.
4. Charge it with `POST /v1/saved-methods/{id}/charge` and a normal create-payment body. The payment settles at once, or is cancelled when the charge fails.
5. Remove it with `DELETE /v1/saved-methods/{id}`.

Saving and charging need the `saved:write` scope. A saved method can only be used for the customer it was saved for.
