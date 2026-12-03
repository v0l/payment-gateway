use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

const MUTATING: [&str; 4] = ["post", "put", "patch", "delete"];

const ROUTER_FILES: [(&str, &str); 3] = [
    ("src/api/tenant.rs", "/v1"),
    ("src/api/admin.rs", "/admin"),
    ("src/api/console/mod.rs", "/console/api"),
];

const NOT_STATE_CHANGING: [(&str, &str); 2] = [
    (
        "POST /console/api/2fa/setup",
        "stores a pending secret that does nothing until activate, which is audited",
    ),
    (
        "POST /console/api/projects/{id}/webhook-verify",
        "pure signature check, nothing is stored",
    ),
];

const AUDITED: &[(&str, &str)] = &[
    ("POST /v1/payments", "PaymentCreated"),
    ("POST /v1/payments/{id}/attempts", "AttemptCreated"),
    ("POST /v1/payments/{id}/cancel", "PaymentCancelled"),
    ("POST /v1/payments/{id}/refund", "RefundRequested"),
    ("POST /v1/withdrawals", "WithdrawalRequested"),
    ("POST /v1/saved-methods", "SavedMethodImported"),
    ("DELETE /v1/saved-methods/{id}", "SavedMethodDeleted"),
    ("POST /v1/saved-methods/{id}/charge", "SavedMethodCharged"),
    ("POST /v1/plans", "PlanCreated"),
    ("POST /v1/plans/{id}/archive", "PlanArchived"),
    ("POST /v1/subscriptions", "SubscriptionCreated"),
    ("POST /v1/subscriptions/{id}/pause", "SubscriptionPaused"),
    ("POST /v1/subscriptions/{id}/resume", "SubscriptionResumed"),
    (
        "POST /v1/subscriptions/{id}/cancel",
        "SubscriptionCancelled",
    ),
    (
        "POST /v1/subscriptions/{id}/change-plan",
        "SubscriptionChanged",
    ),
    ("POST /admin/tenants", "ProjectCreated"),
    ("POST /admin/tenants/{id}/settings", "SettingsChanged"),
    ("POST /admin/tenants/{id}/branding", "SettingsChanged"),
    ("POST /admin/tenants/{id}/enabled", "ProjectEnabledChanged"),
    ("POST /admin/tenants/{id}/rotate-key", "KeyRotated"),
    ("POST /admin/tenants/{id}/providers", "ProviderCreated"),
    (
        "POST /admin/tenants/{id}/providers/{provider_id}/enabled",
        "ProviderEnabled",
    ),
    ("POST /admin/invites", "InviteCreated"),
    ("POST /admin/ops-runs", "OpsRunRecorded"),
    ("POST /admin/shared", "SharedProviderCreated"),
    ("POST /admin/shared/{id}", "SharedProviderUpdated"),
    (
        "POST /admin/shared/{id}/tenants/{tenant}/fee",
        "SharedFeeOverridden",
    ),
    (
        "POST /admin/tenants/{id}/allow-negative",
        "AllowNegativeChanged",
    ),
    ("POST /admin/deliveries/{id}/replay", "DeliveryReplayed"),
    ("POST /console/api/login", "LoginOk"),
    ("POST /console/api/logout", "Logout"),
    ("POST /console/api/signup", "InviteUsed"),
    ("POST /console/api/signup/request", "SignupRequested"),
    ("POST /console/api/terms/accept", "TermsAccepted"),
    ("POST /console/api/reset", "PasswordResetRequested"),
    ("POST /console/api/reset/confirm", "PasswordReset"),
    ("POST /console/api/email", "EmailChangeRequested"),
    ("POST /console/api/email/confirm", "EmailChanged"),
    ("POST /console/api/notifications", "NotificationsChanged"),
    ("POST /console/api/login/2fa", "LoginOk"),
    ("POST /console/api/password", "PasswordChanged"),
    (
        "DELETE /console/api/account/sessions/{id}",
        "SessionRevoked",
    ),
    (
        "POST /console/api/account/sessions/revoke-others",
        "SessionsRevokedOthers",
    ),
    ("POST /console/api/2fa/activate", "TwoFactorEnabled"),
    ("POST /console/api/2fa/disable", "TwoFactorDisabled"),
    (
        "POST /console/api/2fa/recovery-codes",
        "TwoFactorRecoveryRegenerated",
    ),
    (
        "POST /console/api/projects/{id}/require-2fa",
        "ProjectRequire2faChanged",
    ),
    ("POST /console/api/projects", "ProjectCreated"),
    (
        "POST /console/api/projects/{id}/settings",
        "SettingsChanged",
    ),
    (
        "POST /console/api/projects/{id}/branding",
        "SettingsChanged",
    ),
    (
        "POST /console/api/admin/projects/{id}/limits",
        "LimitsChanged",
    ),
    ("POST /console/api/projects/{id}/rotate-key", "KeyRotated"),
    (
        "POST /console/api/projects/{id}/rotate-webhook-secret",
        "WebhookSecretRotated",
    ),
    (
        "POST /console/api/projects/{id}/providers",
        "ProviderCreated",
    ),
    (
        "POST /console/api/projects/{id}/providers/{pid}",
        "ProviderUpdated",
    ),
    (
        "DELETE /console/api/projects/{id}/providers/{pid}",
        "ProviderDeleted",
    ),
    (
        "POST /console/api/projects/{id}/providers/{pid}/test",
        "ProviderTested",
    ),
    (
        "POST /console/api/projects/{id}/providers/{pid}/rescan",
        "ProviderRescanned",
    ),
    (
        "POST /console/api/projects/{id}/providers/{pid}/enabled",
        "ProviderEnabled",
    ),
    ("POST /console/api/projects/{id}/payments", "PaymentCreated"),
    (
        "POST /console/api/projects/{id}/payments/{payment}/attempts",
        "AttemptCreated",
    ),
    (
        "POST /console/api/projects/{id}/payments/{payment}/cancel",
        "PaymentCancelled",
    ),
    (
        "POST /console/api/projects/{id}/payments/{payment}/refund",
        "RefundRequested",
    ),
    ("POST /console/api/projects/{id}/keys", "ApiKeyCreated"),
    (
        "POST /console/api/projects/{id}/keys/{key}/revoke",
        "ApiKeyRevoked",
    ),
    (
        "POST /console/api/projects/{id}/webhook-endpoints",
        "WebhookEndpointCreated",
    ),
    (
        "POST /console/api/projects/{id}/webhook-endpoints/{endpoint}",
        "WebhookEndpointUpdated",
    ),
    (
        "DELETE /console/api/projects/{id}/webhook-endpoints/{endpoint}",
        "WebhookEndpointDeleted",
    ),
    (
        "POST /console/api/projects/{id}/webhook-endpoints/{endpoint}/rotate-secret",
        "WebhookEndpointSecretRotated",
    ),
    (
        "POST /console/api/projects/{id}/webhook-endpoints/{endpoint}/test",
        "WebhookTestSent",
    ),
    (
        "POST /console/api/projects/{id}/attention/bulk",
        "PaymentsBulkCancelled",
    ),
    (
        "POST /console/api/projects/{id}/settings/legal",
        "LegalDetailsChanged",
    ),
    (
        "POST /console/api/projects/{id}/settings/notifications",
        "NotificationPrefsChanged",
    ),
    (
        "POST /console/api/projects/{id}/settings/enabled",
        "ProjectEnabledChanged",
    ),
    (
        "POST /console/api/projects/{id}/delete-request",
        "ProjectDeleteRequested",
    ),
    (
        "DELETE /console/api/projects/{id}/delete-request",
        "ProjectDeleteCancelled",
    ),
    (
        "POST /console/api/projects/{id}/delete-confirm",
        "ProjectDeleted",
    ),
    (
        "DELETE /console/api/projects/{id}/customers/{customer}/saved-methods/{method}",
        "SavedMethodDeleted",
    ),
    (
        "POST /console/api/projects/{id}/payments-bulk-cancel",
        "PaymentsBulkCancelled",
    ),
    (
        "POST /console/api/projects/{id}/manual-paid",
        "ManualPaidToggled",
    ),
    (
        "POST /console/api/projects/{id}/saved-views",
        "SavedViewChanged",
    ),
    (
        "DELETE /console/api/projects/{id}/saved-views/{view}",
        "SavedViewChanged",
    ),
    (
        "POST /console/api/projects/{id}/payments/{payment}/notes",
        "PaymentNoteAdded",
    ),
    (
        "POST /console/api/projects/{id}/payments/{payment}/mark-paid",
        "PaymentMarkedPaid",
    ),
    (
        "POST /console/api/projects/{id}/deliveries/{delivery}/replay",
        "DeliveryReplayed",
    ),
    (
        "POST /console/api/projects/{id}/deliveries-resend-failed",
        "DeliveriesResent",
    ),
    (
        "POST /console/api/projects/{id}/payments/{payment}/resend-webhook",
        "DeliveriesResent",
    ),
    ("POST /console/api/projects/{id}/invites", "InviteCreated"),
    (
        "DELETE /console/api/projects/{id}/members/{account}",
        "MemberRemoved",
    ),
    ("POST /console/api/projects/{id}/plans", "PlanCreated"),
    (
        "POST /console/api/projects/{id}/plans/{plan}/archive",
        "PlanArchived",
    ),
    (
        "POST /console/api/projects/{id}/subscriptions",
        "SubscriptionCreated",
    ),
    (
        "POST /console/api/projects/{id}/subscriptions/{sub}/{action}",
        "SubscriptionChanged",
    ),
    (
        "POST /console/api/projects/{id}/shared/{shared}/enabled",
        "SharedMethodEnabled",
    ),
    ("POST /console/api/admin/shared", "SharedProviderCreated"),
    (
        "POST /console/api/admin/shared/{id}",
        "SharedProviderUpdated",
    ),
    (
        "POST /console/api/admin/shared/{id}/projects/{tenant}/fee",
        "SharedFeeOverridden",
    ),
    (
        "POST /console/api/admin/projects/{id}/allow-negative",
        "AllowNegativeChanged",
    ),
    (
        "POST /console/api/projects/{id}/payout-destinations",
        "PayoutDestinationAdded",
    ),
    (
        "DELETE /console/api/projects/{id}/payout-destinations/{did}",
        "PayoutDestinationRemoved",
    ),
    (
        "POST /console/api/projects/{id}/payout-destinations/{did}/verify",
        "PayoutDestinationVerified",
    ),
    (
        "POST /console/api/projects/{id}/withdrawals",
        "WithdrawalRequested",
    ),
    (
        "POST /console/api/projects/{id}/withdrawals/{wid}/cancel",
        "WithdrawalCancelled",
    ),
    (
        "POST /console/api/admin/withdrawals/{wid}/approve",
        "WithdrawalApproved",
    ),
    (
        "POST /console/api/admin/withdrawals/{wid}/reject",
        "WithdrawalRejected",
    ),
    (
        "POST /console/api/admin/projects/{id}/payout-limits",
        "PayoutLimitsChanged",
    ),
    ("POST /console/api/admin/treasury/run", "TreasuryReconciled"),
    (
        "POST /console/api/admin/accounts/{id}/disabled",
        "AccountDisabled",
    ),
    ("POST /console/api/admin/invites", "InviteCreated"),
    (
        "POST /console/api/admin/projects/{id}/trusted",
        "ProjectTrustChanged",
    ),
    (
        "POST /console/api/admin/platform/plans",
        "PlatformPlanDefined",
    ),
    (
        "POST /console/api/admin/platform/plans/{id}",
        "PlatformPlanDefined",
    ),
    (
        "POST /console/api/admin/platform/tenant",
        "PlatformAccountSet",
    ),
    (
        "POST /console/api/admin/projects/{id}/platform/plan",
        "PlatformPlanChanged",
    ),
    (
        "POST /console/api/admin/projects/{id}/platform/credit",
        "PlatformCredited",
    ),
    (
        "POST /console/api/admin/projects/{id}/platform/invoices/{invoice}/waive",
        "PlatformInvoiceWaived",
    ),
];

fn is_ident(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn mutating_routes(source: &str, prefix: &str) -> Vec<String> {
    let mut found = vec![];
    let mut rest = source;
    while let Some(at) = rest.find(".route(") {
        let after = &rest[at + ".route(".len()..];
        let mut depth = 1;
        let mut end = after.len();
        for (i, c) in after.char_indices() {
            match c {
                '(' => depth += 1,
                ')' => {
                    depth -= 1;
                    if depth == 0 {
                        end = i;
                        break;
                    }
                }
                _ => {}
            }
        }
        let chunk = &after[..end];
        if let Some(open) = chunk.find('"') {
            let tail = &chunk[open + 1..];
            if let Some(close) = tail.find('"') {
                let path = &tail[..close];
                let call = &tail[close + 1..];
                for method in MUTATING {
                    let needle = format!("{method}(");
                    let mut from = 0;
                    while let Some(i) = call[from..].find(&needle) {
                        let pos = from + i;
                        let before = call[..pos].chars().next_back();
                        if !before.is_some_and(is_ident) {
                            found.push(format!("{} {prefix}{path}", method.to_uppercase()));
                        }
                        from = pos + needle.len();
                    }
                }
            }
        }
        rest = &after[end.min(after.len())..];
    }
    found
}

fn unlisted(routes: &[String], audited: &BTreeSet<&str>, allowed: &BTreeSet<&str>) -> Vec<String> {
    routes
        .iter()
        .filter(|r| !audited.contains(r.as_str()) && !allowed.contains(r.as_str()))
        .cloned()
        .collect()
}

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn all_routes() -> Vec<String> {
    let mut routes = vec![];
    for (file, prefix) in ROUTER_FILES {
        let text = fs::read_to_string(root().join(file)).unwrap();
        routes.extend(mutating_routes(&text, prefix));
    }
    routes
}

fn rust_sources(dir: &Path, out: &mut Vec<String>) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            rust_sources(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") && !path.ends_with("audit.rs") {
            out.push(fs::read_to_string(&path).unwrap());
        }
    }
}

fn sets() -> (BTreeSet<&'static str>, BTreeSet<&'static str>) {
    (
        AUDITED.iter().map(|(r, _)| *r).collect(),
        NOT_STATE_CHANGING.iter().map(|(r, _)| *r).collect(),
    )
}

#[test]
fn every_state_changing_route_is_audited_or_explicitly_allowed() {
    let (audited, allowed) = sets();
    let routes = all_routes();
    assert!(routes.len() > 100, "router scan found {}", routes.len());
    let missing = unlisted(&routes, &audited, &allowed);
    assert!(
        missing.is_empty(),
        "state changing routes with no audit entry in tests/audit_sweep.rs: {missing:#?}"
    );
}

#[test]
fn table_entries_name_real_routes_and_real_actions() {
    let routes: BTreeSet<String> = all_routes().into_iter().collect();
    let mut sources = vec![];
    rust_sources(&root().join("src"), &mut sources);
    let code = sources.join("\n");
    for (route, variant) in AUDITED.iter().copied() {
        assert!(routes.contains(route), "stale table entry {route}");
        assert!(
            code.contains(&format!("Action::{variant}")),
            "{route} expects Action::{variant}, which no handler records"
        );
    }
    for (route, reason) in NOT_STATE_CHANGING {
        assert!(routes.contains(route), "stale allowlist entry {route}");
        assert!(!reason.is_empty());
    }
}

#[test]
fn a_new_route_without_an_entry_fails_the_sweep() {
    let (audited, allowed) = sets();
    let added = r#"
        .route("/payments/{id}/capture", post(capture))
        .route("/things", get(list_things).delete(drop_thing))
        .route("/read_only", get(post_office))
    "#;
    let routes = mutating_routes(added, "/v1");
    assert_eq!(
        unlisted(&routes, &audited, &allowed),
        vec![
            "POST /v1/payments/{id}/capture".to_string(),
            "DELETE /v1/things".to_string()
        ]
    );
}
