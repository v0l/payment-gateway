import test from "node:test";
import assert from "node:assert/strict";
import { Gateway, GatewayError } from "../dist/esm/index.js";

function fakeFetch(responses) {
  const calls = [];
  const fn = async (url, init) => {
    calls.push({ url, init });
    const r = responses.shift();
    if (r instanceof Error) throw r;
    return new Response(r.body === undefined ? "" : JSON.stringify(r.body), { status: r.status, headers: r.headers });
  };
  fn.calls = calls;
  return fn;
}

function client(responses, extra = {}) {
  const f = fakeFetch(responses);
  const sleeps = [];
  const gw = new Gateway({ baseUrl: "http://gw/", apiKey: "k", fetch: f, sleep: async (ms) => sleeps.push(ms), ...extra });
  return { gw, f, sleeps };
}

test("retries 429 honoring retry-after, then succeeds", async () => {
  const { gw, f, sleeps } = client([
    { status: 429, body: { error: "slow" }, headers: { "retry-after": "2" } },
    { status: 200, body: { id: "p" } },
  ]);
  assert.equal((await gw.getPayment("p")).id, "p");
  assert.equal(f.calls.length, 2);
  assert.deepEqual(sleeps, [2000]);
});

test("retries 5xx up to the limit and then throws GatewayError", async () => {
  const { gw, f } = client([1, 2, 3, 4].map(() => ({ status: 503, body: { error: "down" } })), { maxRetries: 2 });
  await assert.rejects(gw.getPayment("p"), (e) => e instanceof GatewayError && e.status === 503);
  assert.equal(f.calls.length, 3);
});

test("create reuses one idempotency key across retries", async () => {
  const { gw, f } = client([
    { status: 500, body: { error: "x" } },
    { status: 201, body: { id: "p" } },
  ]);
  await gw.createPayment({ amount: 1, currency: "EUR" });
  const keys = f.calls.map((c) => c.init.headers["idempotency-key"]);
  assert.ok(keys[0]);
  assert.equal(keys[0], keys[1]);
});

test("does not retry 4xx and exposes the error detail", async () => {
  const { gw, f } = client([
    { status: 400, body: { error: "bad", error_detail: { code: "invalid_request", message: "bad", field: "amount" } } },
  ]);
  await assert.rejects(gw.createPayment({ amount: 0, currency: "EUR" }), (e) => e.code === "invalid_request" && e.field === "amount");
  assert.equal(f.calls.length, 1);
});

test("does not retry a non-idempotent post on 500", async () => {
  const { gw, f } = client([{ status: 500, body: { error: "x" } }]);
  await assert.rejects(gw.cancelPayment("p"), GatewayError);
  assert.equal(f.calls.length, 1);
});

test("refund sends an idempotency key and reuses it across retries", async () => {
  const { gw, f } = client([
    { status: 500, body: { error: "x" } },
    { status: 200, body: { id: 1 } },
  ]);
  await gw.refundPayment("p", { amount: 100 });
  const keys = f.calls.map((c) => c.init.headers["idempotency-key"]);
  assert.ok(keys[0]);
  assert.equal(keys[0], keys[1]);
  const { gw: gw2, f: f2 } = client([{ status: 200, body: { id: 1 } }]);
  await gw2.refundPayment("p", { amount: 100 }, { idempotencyKey: "mine" });
  assert.equal(f2.calls[0].init.headers["idempotency-key"], "mine");
});

test("pagination iterator follows x-next-cursor", async () => {
  const { gw, f } = client([
    { status: 200, body: [{ id: "a" }], headers: { "x-next-cursor": "c1" } },
    { status: 200, body: [{ id: "b" }] },
  ]);
  const ids = [];
  for await (const p of gw.listPayments({ limit: 1 })) ids.push(p.id);
  assert.deepEqual(ids, ["a", "b"]);
  assert.match(f.calls[1].url, /cursor=c1/);
});

test("payments can be filtered by dispute status and refunded with force", async () => {
  const { gw, f } = client([
    { status: 200, body: [{ id: "a", disputed: true, dispute_status: "open" }] },
    { status: 200, body: { id: 1 } },
  ]);
  const found = [];
  for await (const p of gw.listPayments({ dispute_status: "open" })) found.push(p);
  assert.match(f.calls[0].url, /\/v1\/payments\?dispute_status=open$/);
  assert.equal(found[0].disputed, true);
  assert.equal(found[0].dispute_status, "open");
  await gw.refundPayment("a", { amount: 1, force: true });
  assert.equal(JSON.parse(f.calls[1].init.body).force, true);
});

function sent(f, i = 0) {
  const c = f.calls[i];
  return { method: c.init.method, path: c.url.replace("http://gw", ""), body: c.init.body === undefined ? undefined : JSON.parse(c.init.body), headers: c.init.headers };
}

test("plan methods use the plan paths and bodies", async () => {
  const { gw, f } = client([
    { status: 201, body: { id: 1 } },
    { status: 200, body: { id: 1 } },
    { status: 200, body: { id: 1 } },
  ]);
  await gw.createPlan({ name: "Pro", amount: 1500, currency: "EUR", interval: "month" }, { idempotencyKey: "k1" });
  await gw.getPlan(1);
  await gw.archivePlan(1);
  assert.deepEqual([sent(f, 0).method, sent(f, 0).path], ["POST", "/v1/plans"]);
  assert.deepEqual(sent(f, 0).body, { name: "Pro", amount: 1500, currency: "EUR", interval: "month" });
  assert.equal(sent(f, 0).headers["idempotency-key"], "k1");
  assert.deepEqual([sent(f, 1).method, sent(f, 1).path], ["GET", "/v1/plans/1"]);
  assert.deepEqual([sent(f, 2).method, sent(f, 2).path], ["POST", "/v1/plans/1/archive"]);
});

test("create calls get a generated idempotency key", async () => {
  const { gw, f } = client([
    { status: 201, body: { id: 1 } },
    { status: 201, body: { id: 1 } },
  ]);
  await gw.createPlan({ name: "P", amount: 1, currency: "EUR" });
  await gw.createSubscription({ customer_ref: "c", plan_id: 1 });
  assert.ok(sent(f, 0).headers["idempotency-key"]);
  assert.ok(sent(f, 1).headers["idempotency-key"]);
});

test("subscription methods use the subscription paths and bodies", async () => {
  const { gw, f } = client([1, 2, 3, 4, 5, 6].map(() => ({ status: 200, body: { id: 7 } })));
  await gw.createSubscription({ customer_ref: "c", plan_id: 1, saved_method_id: 2 });
  await gw.getSubscription(7);
  await gw.pauseSubscription(7);
  await gw.resumeSubscription(7);
  await gw.cancelSubscription(7, { at_period_end: true });
  await gw.changePlan(7, { plan_id: 2, proration: "prorate" });
  const calls = [0, 1, 2, 3, 4, 5].map((i) => sent(f, i));
  assert.deepEqual(
    calls.map((c) => [c.method, c.path]),
    [
      ["POST", "/v1/subscriptions"],
      ["GET", "/v1/subscriptions/7"],
      ["POST", "/v1/subscriptions/7/pause"],
      ["POST", "/v1/subscriptions/7/resume"],
      ["POST", "/v1/subscriptions/7/cancel"],
      ["POST", "/v1/subscriptions/7/change-plan"],
    ],
  );
  assert.deepEqual(calls[0].body, { customer_ref: "c", plan_id: 1, saved_method_id: 2 });
  assert.deepEqual(calls[4].body, { at_period_end: true });
  assert.deepEqual(calls[5].body, { plan_id: 2, proration: "prorate" });
});

test("listSubscriptions filters and follows the cursor, listPlans pages", async () => {
  const { gw, f } = client([
    { status: 200, body: [{ id: 1 }], headers: { "x-next-cursor": "c1" } },
    { status: 200, body: [{ id: 2 }] },
    { status: 200, body: [{ id: 3 }] },
  ]);
  const ids = [];
  for await (const s of gw.listSubscriptions({ customer_ref: "c", status: "active", limit: 1 })) ids.push(s.id);
  assert.deepEqual(ids, [1, 2]);
  assert.match(f.calls[0].url, /\/v1\/subscriptions\?customer_ref=c&status=active&limit=1$/);
  assert.match(f.calls[1].url, /cursor=c1/);
  for await (const p of gw.listPlans()) ids.push(p.id);
  assert.match(f.calls[2].url, /\/v1\/plans$/);
});

test("getBalance and listLedger use their paths and follow the cursor", async () => {
  const { gw, f } = client([
    { status: 200, body: { balances: [{ currency: "BTC", available: 90, reserved: 10, total: 100 }] } },
    { status: 200, body: [{ id: 2 }], headers: { "x-next-cursor": "c1" } },
    { status: 200, body: [{ id: 1 }] },
  ]);
  assert.equal((await gw.getBalance()).balances[0].total, 100);
  const ids = [];
  for await (const e of gw.listLedger({ kind: "fee", limit: 1 })) ids.push(e.id);
  assert.deepEqual(ids, [2, 1]);
  assert.match(f.calls[0].url, /\/v1\/balance$/);
  assert.match(f.calls[1].url, /\/v1\/ledger\?kind=fee&limit=1$/);
  assert.match(f.calls[2].url, /cursor=c1/);
});

test("project, rates and saved method import use their paths", async () => {
  const { gw, f } = client([
    { status: 200, body: { id: 1, name: "n", customer_receipts: true } },
    { status: 200, body: { btc: { EUR: 1 } } },
    { status: 200, body: { id: 9 } },
  ]);
  assert.equal((await gw.getProject()).name, "n");
  assert.deepEqual((await gw.rates()).btc, { EUR: 1 });
  await gw.importSavedMethod({ customer_ref: "c", provider_id: 3, external_customer_id: "cus", external_id: "pm" });
  assert.equal(sent(f, 0).path, "/v1/project");
  assert.equal(sent(f, 1).path, "/v1/rates");
  assert.deepEqual([sent(f, 2).method, sent(f, 2).path], ["POST", "/v1/saved-methods"]);
  assert.deepEqual(sent(f, 2).body, { customer_ref: "c", provider_id: 3, external_customer_id: "cus", external_id: "pm" });
});

test("a missing plan surfaces as GatewayError 404", async () => {
  const { gw } = client([{ status: 404, body: { error: "not found" } }]);
  await assert.rejects(gw.getPlan(99), (e) => e instanceof GatewayError && e.status === 404);
});

test("createPayment sends typed line items without an amount", async () => {
  const { gw, f } = client([{ status: 201, body: { id: "p" } }]);
  await gw.createPayment({ currency: "EUR", line_items: [{ name: "a", unit_amount: 100, quantity: 2 }, { name: "b", unit_amount: 50 }] });
  assert.deepEqual(sent(f).body, { currency: "EUR", line_items: [{ name: "a", unit_amount: 100, quantity: 2 }, { name: "b", unit_amount: 50 }] });
});

test("webhook event types cover billing, deposits and withdrawals", async () => {
  const { WEBHOOK_EVENT_TYPES } = await import("../dist/esm/index.js");
  for (const t of ["subscription.created", "subscription.cancelled", "invoice.paid", "invoice.payment_required", "attempt.received", "withdrawal.completed"]) {
    assert.ok(WEBHOOK_EVENT_TYPES.includes(t), t);
  }
});
