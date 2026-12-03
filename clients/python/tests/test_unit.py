import json
import pathlib
import sys
import unittest

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[1]))

from payment_gateway import (  # noqa: E402
    Gateway,
    GatewayError,
    NetworkError,
    WEBHOOK_EVENT_TYPES,
    WebhookVerificationError,
    sign_webhook,
    verify_webhook,
)

VECTORS = json.loads((pathlib.Path(__file__).resolve().parents[2] / "test-vectors" / "webhook.json").read_text())
HEADER = VECTORS["header"]


class WebhookTests(unittest.TestCase):
    def test_signatures_match_server_vectors(self):
        for v in VECTORS["vectors"]:
            self.assertEqual(sign_webhook(v["body"], v["secret"], v["timestamp"]), v["signature"])

    def test_verifies_server_vectors(self):
        for v in VECTORS["vectors"]:
            if v["body"]:
                verify_webhook(v["body"].encode(), {"X-Gateway-Signature": v["header"]}, v["secret"], 300, v["timestamp"] + 5)

    def test_rejects_tampering(self):
        v = VECTORS["vectors"][0]
        headers = {HEADER: v["header"]}
        now = v["timestamp"]
        with self.assertRaises(WebhookVerificationError):
            verify_webhook(v["body"] + " ", headers, v["secret"], 300, now)
        with self.assertRaises(WebhookVerificationError):
            verify_webhook(v["body"], headers, "wrong", 300, now)
        replay = v["header"].replace(f"t={v['timestamp']}", f"t={v['timestamp'] + 1}")
        with self.assertRaises(WebhookVerificationError):
            verify_webhook(v["body"], {HEADER: replay}, v["secret"], 300, now)

    def test_tolerance(self):
        v = VECTORS["vectors"][0]
        headers = {HEADER: v["header"]}
        t = v["timestamp"]
        with self.assertRaises(WebhookVerificationError) as ctx:
            verify_webhook(v["body"], headers, v["secret"], 300, t + 301)
        self.assertEqual(ctx.exception.reason, "timestamp_outside_tolerance")
        with self.assertRaises(WebhookVerificationError):
            verify_webhook(v["body"], headers, v["secret"], 300, t - 301)
        verify_webhook(v["body"], headers, v["secret"], 300, t + 300)
        verify_webhook(v["body"], headers, v["secret"], 0, t + 10**6)

    def test_headers_object_that_iterates_pairs(self):
        v = VECTORS["vectors"][0]
        headers = PairIterHeaders([("X-Gateway-Signature", v["header"])])
        verify_webhook(v["body"], headers, v["secret"], 300, v["timestamp"])

    def test_overlap_vectors_verify_with_either_secret_or_a_list(self):
        for v in VECTORS["overlap_vectors"]:
            headers = {HEADER: v["header"]}
            for secret in v["secrets"]:
                verify_webhook(v["body"], headers, secret, 300, v["timestamp"])
            verify_webhook(v["body"], headers, v["secrets"], 300, v["timestamp"])
            verify_webhook(v["body"], headers, ["nope", v["secrets"][1]], 300, v["timestamp"])
            for bad in (["nope", "other"], []):
                with self.assertRaises(WebhookVerificationError) as ctx:
                    verify_webhook(v["body"], headers, bad, 300, v["timestamp"])
                self.assertEqual(ctx.exception.reason, "signature_mismatch")

    def test_missing_and_malformed(self):
        v = VECTORS["vectors"][0]
        with self.assertRaises(WebhookVerificationError) as ctx:
            verify_webhook(v["body"], {}, v["secret"])
        self.assertEqual(ctx.exception.reason, "missing_header")
        with self.assertRaises(WebhookVerificationError) as ctx:
            verify_webhook(v["body"], {HEADER: "t=abc,v1=00"}, v["secret"])
        self.assertEqual(ctx.exception.reason, "malformed_header")


class PairIterHeaders:
    def __init__(self, items):
        self._items = items

    def __iter__(self):
        return iter(self._items)

    def get(self, key, default=None):
        for k, v in self._items:
            if k.lower() == key.lower():
                return v
        return default


def scripted(responses):
    calls = []

    def transport(method, url, headers, body, timeout):
        calls.append((method, url, headers, body))
        r = responses.pop(0)
        if isinstance(r, Exception):
            raise r
        status, payload, extra = r
        return status, extra, json.dumps(payload).encode()

    return transport, calls


class ClientTests(unittest.TestCase):
    def make(self, responses, **kw):
        transport, calls = scripted(responses)
        sleeps = []
        gw = Gateway("http://gw/", "k", transport=transport, sleep=sleeps.append, **kw)
        return gw, calls, sleeps

    def test_retry_after_on_429(self):
        gw, calls, sleeps = self.make([(429, {"error": "slow"}, {"retry-after": "2"}), (200, {"id": "p"}, {})])
        self.assertEqual(gw.get_payment("p")["id"], "p")
        self.assertEqual(sleeps, [2.0])
        self.assertEqual(len(calls), 2)

    def test_gives_up_on_5xx(self):
        gw, calls, _ = self.make([(503, {"error": "x"}, {})] * 3, max_retries=2)
        with self.assertRaises(GatewayError) as ctx:
            gw.get_payment("p")
        self.assertEqual(ctx.exception.status, 503)
        self.assertEqual(len(calls), 3)

    def test_idempotency_key_stable_across_retries(self):
        gw, calls, _ = self.make([(500, {"error": "x"}, {}), (201, {"id": "p"}, {})])
        gw.create_payment(amount=1, currency="EUR")
        keys = [c[2]["idempotency-key"] for c in calls]
        self.assertTrue(keys[0])
        self.assertEqual(keys[0], keys[1])

    def test_error_detail_and_no_retry_on_4xx(self):
        body = {"error": "bad", "error_detail": {"code": "invalid_request", "message": "bad", "field": "amount"}}
        gw, calls, _ = self.make([(400, body, {})])
        with self.assertRaises(GatewayError) as ctx:
            gw.create_payment(amount=0, currency="EUR")
        self.assertEqual((ctx.exception.code, ctx.exception.field), ("invalid_request", "amount"))
        self.assertEqual(len(calls), 1)

    def test_no_retry_for_unkeyed_post(self):
        gw, calls, _ = self.make([(500, {"error": "x"}, {})])
        with self.assertRaises(GatewayError):
            gw.cancel_payment("p")
        self.assertEqual(len(calls), 1)

    def test_refund_sends_key_and_reuses_it_on_retry(self):
        gw, calls, _ = self.make([(500, {"error": "x"}, {}), (200, {"id": 1}, {})])
        gw.refund_payment("p", amount=100)
        keys = [c[2]["idempotency-key"] for c in calls]
        self.assertTrue(keys[0])
        self.assertEqual(keys[0], keys[1])
        gw, calls, _ = self.make([(200, {"id": 1}, {})])
        gw.refund_payment("p", idempotency_key="mine", amount=100)
        self.assertEqual(calls[0][2]["idempotency-key"], "mine")

    def test_network_error_retried_for_get(self):
        gw, calls, _ = self.make([NetworkError("down"), (200, {"id": "p"}, {})])
        self.assertEqual(gw.get_payment("p")["id"], "p")

    def test_pagination(self):
        gw, calls, _ = self.make([(200, [{"id": "a"}], {"x-next-cursor": "c1"}), (200, [{"id": "b"}], {})])
        self.assertEqual([p["id"] for p in gw.list_payments(limit=1)], ["a", "b"])
        self.assertIn("cursor=c1", calls[1][1])

    def sent(self, calls, i=0):
        method, url, headers, body = calls[i]
        return method, url.replace("http://gw", ""), headers, (json.loads(body) if body else None)

    def test_plan_methods(self):
        gw, calls, _ = self.make([(201, {"id": 1}, {}), (200, {"id": 1}, {}), (200, {"id": 1}, {})])
        gw.create_plan(idempotency_key="k1", name="Pro", amount=1500, currency="EUR", interval="month")
        gw.get_plan(1)
        gw.archive_plan(1)
        m, p, h, b = self.sent(calls, 0)
        self.assertEqual((m, p, h["idempotency-key"]), ("POST", "/v1/plans", "k1"))
        self.assertEqual(b, {"name": "Pro", "amount": 1500, "currency": "EUR", "interval": "month"})
        self.assertEqual(self.sent(calls, 1)[:2], ("GET", "/v1/plans/1"))
        self.assertEqual(self.sent(calls, 2)[:2], ("POST", "/v1/plans/1/archive"))

    def test_create_calls_generate_a_key(self):
        gw, calls, _ = self.make([(201, {"id": 1}, {}), (201, {"id": 1}, {})])
        gw.create_plan(name="P", amount=1, currency="EUR")
        gw.create_subscription(customer_ref="c", plan_id=1)
        self.assertTrue(calls[0][2]["idempotency-key"])
        self.assertTrue(calls[1][2]["idempotency-key"])

    def test_subscription_methods(self):
        gw, calls, _ = self.make([(200, {"id": 7}, {})] * 6)
        gw.create_subscription(customer_ref="c", plan_id=1, saved_method_id=2)
        gw.get_subscription(7)
        gw.pause_subscription(7)
        gw.resume_subscription(7)
        gw.cancel_subscription(7, at_period_end=True)
        gw.change_plan(7, 2, proration="prorate")
        seen = [self.sent(calls, i) for i in range(6)]
        self.assertEqual(
            [s[:2] for s in seen],
            [
                ("POST", "/v1/subscriptions"),
                ("GET", "/v1/subscriptions/7"),
                ("POST", "/v1/subscriptions/7/pause"),
                ("POST", "/v1/subscriptions/7/resume"),
                ("POST", "/v1/subscriptions/7/cancel"),
                ("POST", "/v1/subscriptions/7/change-plan"),
            ],
        )
        self.assertEqual(seen[0][3], {"customer_ref": "c", "plan_id": 1, "saved_method_id": 2})
        self.assertEqual(seen[4][3], {"at_period_end": True})
        self.assertEqual(seen[5][3], {"plan_id": 2, "proration": "prorate"})

    def test_cancel_now_sends_an_empty_body(self):
        gw, calls, _ = self.make([(200, {"id": 7}, {})])
        gw.cancel_subscription(7)
        self.assertEqual(self.sent(calls)[3], {})

    def test_list_payments_filters_by_dispute_status(self):
        gw, calls, _ = self.make([(200, [{"id": "a", "disputed": True, "dispute_status": "open"}], {})])
        found = list(gw.list_payments(dispute_status="open", status="paid"))
        self.assertTrue(calls[0][1].endswith("/v1/payments?status=paid&dispute_status=open"))
        self.assertEqual(found[0]["dispute_status"], "open")

    def test_list_subscriptions_filters_and_pages(self):
        gw, calls, _ = self.make([(200, [{"id": 1}], {"x-next-cursor": "c1"}), (200, [{"id": 2}], {}), (200, [], {})])
        ids = [s["id"] for s in gw.list_subscriptions(customer_ref="c", status="active", limit=1)]
        self.assertEqual(ids, [1, 2])
        self.assertTrue(calls[0][1].endswith("/v1/subscriptions?customer_ref=c&status=active&limit=1"))
        self.assertIn("cursor=c1", calls[1][1])
        list(gw.list_plans())
        self.assertTrue(calls[2][1].endswith("/v1/plans"))

    def test_balance_and_ledger(self):
        gw, calls, _ = self.make([(200, {"balances": []}, {}), (200, [{"id": 2}], {"x-next-cursor": "c1"}), (200, [{"id": 1}], {})])
        self.assertEqual(gw.get_balance(), {"balances": []})
        ids = [e["id"] for e in gw.list_ledger(kind="fee", limit=1)]
        self.assertEqual(ids, [2, 1])
        self.assertEqual(self.sent(calls, 0)[:2], ("GET", "/v1/balance"))
        self.assertTrue(calls[1][1].endswith("/v1/ledger?kind=fee&limit=1"))
        self.assertIn("cursor=c1", calls[2][1])

    def test_project_rates_and_import(self):
        gw, calls, _ = self.make([(200, {"id": 1}, {}), (200, {"btc": {}}, {}), (200, {"id": 9}, {})])
        gw.get_project()
        gw.rates()
        gw.import_saved_method(customer_ref="c", provider_id=3, external_customer_id="cus", external_id="pm")
        self.assertEqual(self.sent(calls, 0)[:2], ("GET", "/v1/project"))
        self.assertEqual(self.sent(calls, 1)[:2], ("GET", "/v1/rates"))
        self.assertEqual(self.sent(calls, 2)[:2], ("POST", "/v1/saved-methods"))
        self.assertEqual(
            self.sent(calls, 2)[3],
            {"customer_ref": "c", "provider_id": 3, "external_customer_id": "cus", "external_id": "pm"},
        )

    def test_missing_plan_is_a_404_gateway_error(self):
        gw, _, _ = self.make([(404, {"error": "not found"}, {})])
        with self.assertRaises(GatewayError) as ctx:
            gw.get_plan(99)
        self.assertEqual(ctx.exception.status, 404)

    def test_create_payment_sends_line_items_without_amount(self):
        gw, calls, _ = self.make([(201, {"id": "p"}, {})])
        items: list = [{"name": "a", "unit_amount": 100, "quantity": 2}, {"name": "b", "unit_amount": 50}]
        gw.create_payment(currency="EUR", line_items=items)
        self.assertEqual(self.sent(calls)[3], {"currency": "EUR", "line_items": items})

    def test_webhook_event_types_cover_billing_deposits_and_withdrawals(self):
        for t in ("subscription.created", "subscription.cancelled", "invoice.paid", "invoice.payment_required", "attempt.received", "withdrawal.completed"):
            self.assertIn(t, WEBHOOK_EVENT_TYPES)


if __name__ == "__main__":
    unittest.main()
