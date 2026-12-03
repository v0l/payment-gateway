import test from "node:test";
import assert from "node:assert/strict";
import http from "node:http";
import { Gateway, GatewayError, verifyWebhook, WebhookVerificationError } from "../dist/esm/index.js";

const env = (name) => {
  const v = process.env[name];
  if (!v) throw new Error(`${name} is required`);
  return v;
};

const skip = process.env.GATEWAY_URL ? false : "GATEWAY_URL not set";

function receiver() {
  const received = [];
  const waiters = [];
  const server = http.createServer((req, res) => {
    const chunks = [];
    req.on("data", (c) => chunks.push(c));
    req.on("end", () => {
      const entry = { body: Buffer.concat(chunks), headers: req.headers };
      received.push(entry);
      waiters.splice(0).forEach((w) => w());
      res.end("ok");
    });
  });
  return {
    received,
    server,
    async waitFor(predicate, ms = 20000) {
      const deadline = Date.now() + ms;
      for (;;) {
        const hit = received.find(predicate);
        if (hit) return hit;
        if (Date.now() > deadline) throw new Error("timed out waiting for webhook");
        await new Promise((r) => {
          waiters.push(r);
          setTimeout(r, 200);
        });
      }
    },
  };
}

test("conformance", { skip }, async (t) => {
  const url = env("GATEWAY_URL");
  const secret = env("GATEWAY_WEBHOOK_SECRET");
  const rx = receiver();
  await new Promise((r) => rx.server.listen(0, "127.0.0.1", r));
  t.after(() => rx.server.close());
  const hookUrl = `http://127.0.0.1:${rx.server.address().port}/hook`;
  const admin = await fetch(`${url}/admin/tenants/${env("GATEWAY_TENANT_ID")}/settings`, {
    method: "POST",
    headers: { authorization: `Bearer ${env("GATEWAY_ADMIN_TOKEN")}`, "content-type": "application/json" },
    body: JSON.stringify({ webhook_url: hookUrl }),
  });
  assert.equal(admin.status, 200);

  const gw = new Gateway({ baseUrl: url, apiKey: env("GATEWAY_API_KEY") });
  const reference = `js-${Date.now()}`;
  const key = `key-${reference}`;

  const created = await gw.createPayment({ reference, amount: 1000, currency: "EUR" }, { idempotencyKey: key });
  assert.equal(created.status, "pending");

  const replay = await gw.createPayment({ reference, amount: 1000, currency: "EUR" }, { idempotencyKey: key });
  assert.equal(replay.id, created.id);

  await assert.rejects(
    gw.createPayment({ reference, amount: 2000, currency: "EUR" }, { idempotencyKey: key }),
    (e) => e instanceof GatewayError && e.status === 409,
  );

  const withAttempt = await gw.createAttempt(created.id, { method: "lightning" });
  const lookup = withAttempt.attempts[0].details.payment_hash;
  assert.ok(lookup);

  const hook = await fetch(`${url}/hook/${env("GATEWAY_TENANT_ID")}/${env("GATEWAY_PROVIDER_ID")}`, {
    method: "POST",
    headers: { "x-mock-secret": env("GATEWAY_MOCK_SECRET") },
    body: JSON.stringify({ lookup }),
  });
  assert.equal(hook.status, 200);

  const paidDelivery = await rx.waitFor((d) => {
    try {
      return JSON.parse(d.body.toString()).data.payment.id === created.id && d.headers["x-gateway-event-id"];
    } catch {
      return false;
    }
  });
  const event = verifyWebhook(paidDelivery.body, paidDelivery.headers, secret, 300);
  assert.equal(event.type, "payment.paid");
  assert.equal(event.data.payment.id, created.id);

  const tampered = Buffer.concat([paidDelivery.body, Buffer.from(" ")]);
  assert.throws(() => verifyWebhook(tampered, paidDelivery.headers, secret, 300), WebhookVerificationError);
  assert.throws(() => verifyWebhook(paidDelivery.body, paidDelivery.headers, "whsec_wrong", 300), WebhookVerificationError);

  assert.equal((await gw.getPayment(created.id)).status, "paid");

  const refund = await gw.refundPayment(created.id, { amount: 500 });
  assert.equal(refund.status, "completed");

  const listed = [];
  for await (const p of gw.listPayments({ reference, limit: 1 })) listed.push(p.id);
  assert.deepEqual(listed, [created.id]);

  await assert.rejects(
    gw.createWithdrawal({ amount: 5000000, destination: "not-an-invoice" }),
    (e) => e instanceof GatewayError && e.status === 400,
  );
  const withdrawals = [];
  for await (const w of gw.listWithdrawals()) withdrawals.push(w.id);
  assert.deepEqual(withdrawals, []);

  const cardProvider = Number(env("GATEWAY_CARD_PROVIDER_ID"));
  const customer = `cust-${reference}`;
  const card = { customer_ref: customer, provider_id: cardProvider, external_customer_id: `cus_${reference}`, external_id: `pm_${reference}`, brand: "visa", last4: "4242" };
  const saved = await gw.importSavedMethod(card);
  const savedAgain = await gw.importSavedMethod(card);
  assert.equal(savedAgain.id, saved.id);
  const savedRows = [];
  for await (const m of gw.listSavedMethods({ customer_ref: customer })) savedRows.push(m.id);
  assert.deepEqual(savedRows, [saved.id]);

  const itemised = await gw.createPayment({
    currency: "EUR",
    line_items: [
      { name: "Widget", unit_amount: 700, quantity: 2 },
      { name: "Setup", unit_amount: 300 },
    ],
  });
  assert.equal(itemised.amount, 1700);
  assert.equal((await gw.getPayment(itemised.id)).line_items.length, 2);

  const plan = await gw.createPlan({ name: `plan-${reference}`, amount: 1500, currency: "EUR", interval: "month" });
  const otherPlan = await gw.createPlan({ name: `plan-b-${reference}`, amount: 2500, currency: "EUR", interval: "month" });
  assert.equal(plan.active, true);
  assert.equal((await gw.getPlan(plan.id)).name, plan.name);
  const planIds = [];
  for await (const p of gw.listPlans({ limit: 1 })) planIds.push(p.id);
  assert.ok(planIds.includes(plan.id) && planIds.includes(otherPlan.id));

  const sub = await gw.createSubscription({ customer_ref: customer, plan_id: plan.id, saved_method_id: saved.id });
  assert.equal(sub.status, "active");
  assert.equal((await gw.pauseSubscription(sub.id)).status, "paused");
  assert.equal((await gw.resumeSubscription(sub.id)).status, "active");
  const changed = await gw.changePlan(sub.id, { plan_id: otherPlan.id });
  assert.equal(changed.plan_id, otherPlan.id);
  const second = await gw.createSubscription({ customer_ref: customer, plan_id: plan.id, saved_method_id: saved.id });
  const subIds = [];
  for await (const s of gw.listSubscriptions({ customer_ref: customer, limit: 1 })) subIds.push(s.id);
  assert.deepEqual(subIds.sort(), [sub.id, second.id].sort());
  const cancelled = await gw.cancelSubscription(sub.id);
  assert.equal(cancelled.status, "cancelled");
  const atEnd = await gw.cancelSubscription(second.id, { at_period_end: true });
  assert.equal(atEnd.cancel_at_period_end, true);
  assert.equal((await gw.archivePlan(otherPlan.id)).active, false);

  const project = await gw.getProject();
  assert.equal(project.id, Number(env("GATEWAY_TENANT_ID")));
  assert.ok("btc" in (await gw.rates()));
  assert.ok(Array.isArray((await gw.getBalance()).balances));
  for await (const _ of gw.listLedger()) break;

  const other = new Gateway({ baseUrl: url, apiKey: env("GATEWAY_OTHER_API_KEY") });
  await assert.rejects(other.getPlan(plan.id), (e) => e instanceof GatewayError && e.status === 404);
  await assert.rejects(other.getSubscription(sub.id), (e) => e instanceof GatewayError && e.status === 404);
  await assert.rejects(other.pauseSubscription(second.id), (e) => e instanceof GatewayError && e.status === 404);
});
