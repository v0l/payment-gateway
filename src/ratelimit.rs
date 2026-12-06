use crate::config::Env;
use crate::hashgate::{self, FloodLog, HashGate};
use crate::metrics::Metrics;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::Semaphore;

#[derive(Clone, Copy, Debug)]
pub struct Rule {
    pub burst: u32,
    pub refill_per_sec: f64,
}

impl Rule {
    pub const fn new(burst: u32, refill_per_sec: f64) -> Self {
        Self {
            burst,
            refill_per_sec,
        }
    }
}

pub struct TokenBuckets {
    rule: Rule,
    buckets: Mutex<HashMap<String, (f64, Instant)>>,
}

const SWEEP_AT: usize = 10_000;

impl TokenBuckets {
    pub fn new(rule: Rule) -> Self {
        Self {
            rule,
            buckets: Default::default(),
        }
    }

    pub fn check(&self, key: &str) -> Result<(), u64> {
        self.check_at(key, Instant::now())
    }

    pub fn check_at(&self, key: &str, now: Instant) -> Result<(), u64> {
        let rule = self.rule;
        let mut map = self.buckets.lock().unwrap();
        if map.len() > SWEEP_AT {
            map.retain(|_, (tokens, at)| refilled(rule, *tokens, *at, now) < rule.burst as f64);
        }
        let entry = map
            .entry(key.to_string())
            .or_insert((rule.burst as f64, now));
        let tokens = refilled(rule, entry.0, entry.1, now);
        if tokens >= 1.0 {
            *entry = (tokens - 1.0, now);
            Ok(())
        } else {
            *entry = (tokens, now);
            let wait = (1.0 - tokens) / rule.refill_per_sec.max(f64::MIN_POSITIVE);
            Err(wait.ceil().clamp(1.0, 86_400.0) as u64)
        }
    }
}

fn refilled(rule: Rule, tokens: f64, at: Instant, now: Instant) -> f64 {
    let elapsed = now.saturating_duration_since(at).as_secs_f64();
    (tokens + elapsed * rule.refill_per_sec).min(rule.burst as f64)
}

pub struct RateLimits {
    pub api_key: TokenBuckets,
    pub api_ip: TokenBuckets,
    pub pay_ip: TokenBuckets,
    pub pay_attempt_ip: TokenBuckets,
    pub signup_ip: TokenBuckets,
    pub signup_request_ip: TokenBuckets,
    pub signup_request_email: TokenBuckets,
    pub login_ip: TokenBuckets,
    pub login_global: TokenBuckets,
    pub hash_gate: HashGate,
    pub console_inflight: Arc<Semaphore>,
    pub login_failed_log: FloodLog,
    pub login_request_log: FloodLog,
    pub hook_ip: TokenBuckets,
    pub reset_ip: TokenBuckets,
    pub reset_email: TokenBuckets,
    pub token_confirm_ip: TokenBuckets,
    pub admin_ip: TokenBuckets,
    pub streams: Arc<StreamLimits>,
}

#[derive(Clone, Copy, Debug)]
pub struct RateConfig {
    pub api_key: Rule,
    pub api_ip: Rule,
    pub pay_ip: Rule,
    pub pay_attempt_ip: Rule,
    pub signup_ip: Rule,
    pub login_ip: Rule,
    pub login_global: Rule,
    pub hash_concurrency: usize,
    pub console_inflight: usize,
    pub hook_ip: Rule,
    pub reset_ip: Rule,
    pub reset_email: Rule,
    pub token_confirm_ip: Rule,
    pub admin_ip: Rule,
    pub streams_per_ip: u32,
    pub streams_per_payment: u32,
}

fn parse_rule(value: &str) -> Result<Rule, String> {
    let (burst, refill) = value
        .split_once(':')
        .ok_or("must look like burst:refill, for example 20:0.5")?;
    let burst: u32 = burst
        .trim()
        .parse()
        .ok()
        .filter(|b| *b >= 1)
        .ok_or("burst must be a whole number of at least 1")?;
    let refill = refill.trim();
    let per_sec = match refill.split_once('/') {
        Some((n, secs)) => {
            let n: f64 = n.trim().parse().map_err(|_| "refill is not a number")?;
            let secs: f64 = secs.trim().parse().map_err(|_| "refill is not a number")?;
            n / secs
        }
        None => refill.parse().map_err(|_| "refill is not a number")?,
    };
    if !per_sec.is_finite() || per_sec <= 0.0 {
        return Err("refill must be greater than 0".into());
    }
    Ok(Rule::new(burst, per_sec))
}

fn rule_from_env(env: &mut Env, name: &str, default: Rule) -> Rule {
    match env.optional(name) {
        None => default,
        Some(v) => match parse_rule(&v) {
            Ok(r) => r,
            Err(e) => {
                env.fail(format!("{name}: {e}"));
                default
            }
        },
    }
}

impl RateConfig {
    pub fn from_env(env: &mut Env) -> Self {
        let d = Self::default();
        Self {
            api_key: rule_from_env(env, "RATE_API_KEY", d.api_key),
            api_ip: rule_from_env(env, "RATE_API_IP", d.api_ip),
            pay_ip: rule_from_env(env, "RATE_PAY_IP", d.pay_ip),
            pay_attempt_ip: rule_from_env(env, "RATE_PAY_ATTEMPT_IP", d.pay_attempt_ip),
            signup_ip: rule_from_env(env, "RATE_SIGNUP_IP", d.signup_ip),
            login_ip: rule_from_env(env, "RATE_LOGIN_IP", d.login_ip),
            login_global: rule_from_env(env, "RATE_LOGIN_GLOBAL", d.login_global),
            hash_concurrency: env.number("RATE_HASH_CONCURRENCY", d.hash_concurrency, 1, 256),
            console_inflight: env.number("RATE_CONSOLE_INFLIGHT", d.console_inflight, 1, 100_000),
            hook_ip: rule_from_env(env, "RATE_HOOK_IP", d.hook_ip),
            reset_ip: rule_from_env(env, "RATE_RESET_IP", d.reset_ip),
            reset_email: rule_from_env(env, "RATE_RESET_EMAIL", d.reset_email),
            token_confirm_ip: rule_from_env(env, "RATE_TOKEN_CONFIRM_IP", d.token_confirm_ip),
            admin_ip: rule_from_env(env, "RATE_ADMIN_IP", d.admin_ip),
            streams_per_ip: env.number("RATE_SSE_PER_IP", d.streams_per_ip, 1, 100_000),
            streams_per_payment: env.number(
                "RATE_SSE_PER_PAYMENT",
                d.streams_per_payment,
                1,
                100_000,
            ),
        }
    }
}

impl Default for RateConfig {
    fn default() -> Self {
        let hash_concurrency = hashgate::default_concurrency();
        let login_refill = hashgate::default_login_refill_per_sec(hash_concurrency);
        Self {
            api_key: Rule::new(200, 50.0),
            api_ip: Rule::new(400, 100.0),
            pay_ip: Rule::new(120, 2.0),
            pay_attempt_ip: Rule::new(10, 0.2),
            signup_ip: Rule::new(5, 5.0 / 3600.0),
            login_ip: Rule::new(20, 20.0 / 60.0),
            login_global: Rule::new(login_refill.ceil() as u32, login_refill),
            hash_concurrency,
            console_inflight: 64,
            hook_ip: Rule::new(300, 50.0),
            reset_ip: Rule::new(5, 5.0 / 900.0),
            reset_email: Rule::new(5, 5.0 / 900.0),
            token_confirm_ip: Rule::new(10, 10.0 / 900.0),
            admin_ip: Rule::new(10, 10.0 / 900.0),
            streams_per_ip: 8,
            streams_per_payment: 32,
        }
    }
}

impl RateLimits {
    pub fn new(c: RateConfig) -> Self {
        Self {
            api_key: TokenBuckets::new(c.api_key),
            api_ip: TokenBuckets::new(c.api_ip),
            pay_ip: TokenBuckets::new(c.pay_ip),
            pay_attempt_ip: TokenBuckets::new(c.pay_attempt_ip),
            signup_ip: TokenBuckets::new(c.signup_ip),
            signup_request_ip: TokenBuckets::new(c.signup_ip),
            signup_request_email: TokenBuckets::new(c.reset_email),
            login_ip: TokenBuckets::new(c.login_ip),
            login_global: TokenBuckets::new(c.login_global),
            hash_gate: HashGate::new(c.hash_concurrency),
            console_inflight: Arc::new(Semaphore::new(c.console_inflight)),
            login_failed_log: FloodLog::new(30, Duration::from_secs(60)),
            login_request_log: FloodLog::new(30, Duration::from_secs(60)),
            hook_ip: TokenBuckets::new(c.hook_ip),
            reset_ip: TokenBuckets::new(c.reset_ip),
            reset_email: TokenBuckets::new(c.reset_email),
            token_confirm_ip: TokenBuckets::new(c.token_confirm_ip),
            admin_ip: TokenBuckets::new(c.admin_ip),
            streams: Arc::new(StreamLimits::new(c.streams_per_ip, c.streams_per_payment)),
        }
    }

    pub fn admin_failure(&self, ip: &str) -> Result<(), u64> {
        self.admin_ip.check(ip)
    }

    pub fn for_request(&self, method: &str, path: &str, ip: &str) -> Result<(), u64> {
        if path.starts_with("/v1/") {
            return self.api_ip.check(ip);
        }
        if path.starts_with("/pay/") && path.ends_with("/attempts") && method == "POST" {
            self.pay_attempt_ip.check(ip)?;
            return self.pay_ip.check(ip);
        }
        if path.starts_with("/pay/") || path.starts_with("/embed/") {
            return self.pay_ip.check(ip);
        }
        match path {
            "/console/api/signup" => self.signup_ip.check(ip),
            "/console/api/signup/request" => self.signup_request_ip.check(ip),
            "/console/api/login" | "/console/api/login/2fa" => {
                self.login_ip.check(ip)?;
                self.login_global.check("global")
            }
            "/console/api/reset" => self.reset_ip.check(ip),
            "/console/api/reset/confirm" | "/console/api/email/confirm" => {
                self.token_confirm_ip.check(ip)
            }
            _ if path.starts_with("/hook/") => self.hook_ip.check(ip),
            _ => Ok(()),
        }
    }
}

const STREAM_RETRY_AFTER: u64 = 5;

#[derive(Default)]
struct StreamCounts {
    total: u64,
    by_ip: HashMap<String, u32>,
    by_payment: HashMap<String, u32>,
}

pub struct StreamLimits {
    per_ip: u32,
    per_payment: u32,
    counts: Mutex<StreamCounts>,
}

pub struct StreamGuard {
    limits: Arc<StreamLimits>,
    metrics: Arc<Metrics>,
    ip: String,
    payment: String,
}

impl StreamLimits {
    pub fn new(per_ip: u32, per_payment: u32) -> Self {
        Self {
            per_ip,
            per_payment,
            counts: Default::default(),
        }
    }

    pub fn acquire(
        self: &Arc<Self>,
        ip: &str,
        payment: &str,
        metrics: &Arc<Metrics>,
    ) -> Result<StreamGuard, u64> {
        let mut counts = self.counts.lock().unwrap();
        let ip_open = counts.by_ip.get(ip).copied().unwrap_or(0);
        let payment_open = counts.by_payment.get(payment).copied().unwrap_or(0);
        if ip_open >= self.per_ip || payment_open >= self.per_payment {
            return Err(STREAM_RETRY_AFTER);
        }
        *counts.by_ip.entry(ip.to_string()).or_default() += 1;
        *counts.by_payment.entry(payment.to_string()).or_default() += 1;
        counts.total += 1;
        metrics.set("gateway_sse_streams", &[], counts.total as f64);
        Ok(StreamGuard {
            limits: self.clone(),
            metrics: metrics.clone(),
            ip: ip.to_string(),
            payment: payment.to_string(),
        })
    }
}

fn release(map: &mut HashMap<String, u32>, key: &str) {
    if let Some(n) = map.get_mut(key) {
        *n -= 1;
        if *n == 0 {
            map.remove(key);
        }
    }
}

impl Drop for StreamGuard {
    fn drop(&mut self) {
        let mut counts = self.limits.counts.lock().unwrap();
        release(&mut counts.by_ip, &self.ip);
        release(&mut counts.by_payment, &self.payment);
        counts.total -= 1;
        self.metrics
            .set("gateway_sse_streams", &[], counts.total as f64);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn blocks_at_burst_and_refills() {
        let b = TokenBuckets::new(Rule::new(3, 1.0));
        let t = Instant::now();
        for _ in 0..3 {
            assert!(b.check_at("a", t).is_ok());
        }
        assert_eq!(b.check_at("a", t), Err(1));
        assert!(b.check_at("b", t).is_ok());
        assert!(b.check_at("a", t + Duration::from_millis(1100)).is_ok());
        assert!(b.check_at("a", t + Duration::from_millis(1100)).is_err());
    }

    #[test]
    fn parses_rules() {
        let r = parse_rule("3:1").unwrap();
        assert_eq!((r.burst, r.refill_per_sec), (3, 1.0));
        let r = parse_rule("5:5/3600").unwrap();
        assert!((r.refill_per_sec - 5.0 / 3600.0).abs() < 1e-12);
        for bad in ["3", "0:1", "x:1", "3:0", "3:-1", "3:abc", "3:1/0", ":"] {
            assert!(parse_rule(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn stream_guard_releases_on_drop() {
        let limits = Arc::new(StreamLimits::new(2, 2));
        let m = Arc::new(Metrics::default());
        let a = limits.acquire("ip", "p", &m).unwrap();
        let _b = limits.acquire("ip", "q", &m).unwrap();
        assert!(limits.acquire("ip", "r", &m).is_err());
        assert!(limits.acquire("other", "r", &m).is_ok());
        drop(a);
        assert!(limits.acquire("ip", "r", &m).is_ok());
    }

    #[test]
    fn retry_after_reflects_slow_refill() {
        let b = TokenBuckets::new(Rule::new(1, 0.1));
        let t = Instant::now();
        b.check_at("a", t).unwrap();
        assert_eq!(b.check_at("a", t), Err(10));
    }
}
