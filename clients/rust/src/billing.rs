use serde::{Deserialize, Serialize};

pub const WEBHOOK_EVENT_TYPES: &[&str] = &[
    "payment.created",
    "payment.attempt_created",
    "payment.paid",
    "payment.marked_paid",
    "payment.cancelled",
    "payment.expired",
    "payment.late",
    "payment.late_payment",
    "payment.disputed",
    "payment.dispute_closed",
    "payment.note_added",
    "attempt.failed",
    "attempt.received",
    "refund.requested",
    "refund.completed",
    "refund.failed",
    "subscription.created",
    "subscription.updated",
    "subscription.paused",
    "subscription.resumed",
    "subscription.past_due",
    "subscription.cancelled",
    "invoice.paid",
    "invoice.failed",
    "invoice.payment_required",
    "withdrawal.requested",
    "withdrawal.approved",
    "withdrawal.paid",
    "withdrawal.completed",
    "withdrawal.failed",
    "withdrawal.rejected",
    "withdrawal.cancelled",
];

#[derive(Debug, Clone, Default, Serialize)]
pub struct CreatePlan {
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub amount: u64,
    pub currency: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub interval: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub interval_count: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trial_days: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub grace_days: Option<u32>,
}

impl CreatePlan {
    pub fn new(name: &str, amount: u64, currency: &str) -> Self {
        Self {
            name: name.to_string(),
            amount,
            currency: currency.to_string(),
            ..Default::default()
        }
    }

    pub fn interval(mut self, interval: &str) -> Self {
        self.interval = Some(interval.to_string());
        self
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct Plan {
    pub id: u64,
    pub name: String,
    #[serde(default)]
    pub description: Option<String>,
    pub amount: u64,
    pub currency: String,
    pub interval: String,
    pub interval_count: u32,
    pub trial_days: u32,
    pub grace_days: u32,
    pub active: bool,
    pub created: String,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct CreateSubscription {
    pub customer_ref: String,
    pub plan_id: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub saved_method_id: Option<u64>,
}

impl CreateSubscription {
    pub fn new(customer_ref: &str, plan_id: u64) -> Self {
        Self {
            customer_ref: customer_ref.to_string(),
            plan_id,
            saved_method_id: None,
        }
    }

    pub fn saved_method(mut self, id: u64) -> Self {
        self.saved_method_id = Some(id);
        self
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct ChangePlan {
    pub plan_id: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub proration: Option<String>,
}

impl ChangePlan {
    pub fn new(plan_id: u64) -> Self {
        Self {
            plan_id,
            proration: None,
        }
    }

    pub fn prorate(mut self) -> Self {
        self.proration = Some("prorate".to_string());
        self
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct SubscriptionPeriod {
    pub index: i64,
    pub period_start: String,
    pub period_end: String,
    pub amount: u64,
    pub currency: String,
    pub status: String,
    #[serde(default)]
    pub failures: u32,
    #[serde(default)]
    pub payment_id: Option<String>,
    #[serde(default)]
    pub paid_at: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Subscription {
    pub id: u64,
    pub customer_ref: String,
    pub plan_id: u64,
    #[serde(default)]
    pub saved_method_id: Option<u64>,
    pub status: String,
    pub current_period_start: String,
    pub current_period_end: String,
    #[serde(default)]
    pub trial_end: Option<String>,
    #[serde(default)]
    pub next_charge: Option<String>,
    #[serde(default)]
    pub cancel_at_period_end: bool,
    #[serde(default)]
    pub credit: i64,
    #[serde(default)]
    pub paused_at: Option<String>,
    #[serde(default)]
    pub cancelled_at: Option<String>,
    #[serde(default)]
    pub cancel_reason: Option<String>,
    pub created: String,
    #[serde(default)]
    pub payment_id: Option<String>,
    #[serde(default)]
    pub pay_url: Option<String>,
    #[serde(default)]
    pub periods: Vec<SubscriptionPeriod>,
}

#[derive(Debug, Clone, Default)]
pub struct ListSubscriptions {
    pub customer_ref: Option<String>,
    pub status: Option<String>,
    pub limit: Option<u32>,
}

impl ListSubscriptions {
    pub(crate) fn query(&self) -> Vec<(String, String)> {
        let mut q = vec![];
        if let Some(v) = &self.customer_ref {
            q.push(("customer_ref".into(), v.clone()));
        }
        if let Some(v) = &self.status {
            q.push(("status".into(), v.clone()));
        }
        if let Some(v) = self.limit {
            q.push(("limit".into(), v.to_string()));
        }
        q
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct Project {
    pub id: u64,
    pub name: String,
    #[serde(default)]
    pub customer_receipts: bool,
}
