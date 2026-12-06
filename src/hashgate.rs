use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

pub const MAX_HASH_CONCURRENCY: usize = 8;
pub const OBSERVED_CHECK_SECS: f64 = 0.3;
pub const FULL_RETRY_AFTER_SECS: u64 = 1;

pub fn default_concurrency() -> usize {
    std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1)
        .clamp(1, MAX_HASH_CONCURRENCY)
}

pub fn default_login_refill_per_sec(concurrency: usize) -> f64 {
    concurrency as f64 / OBSERVED_CHECK_SECS
}

pub struct HashGate {
    size: usize,
    permits: Arc<Semaphore>,
    verifications: AtomicU64,
}

pub struct HashPermit {
    _permit: OwnedSemaphorePermit,
}

impl HashGate {
    pub fn new(size: usize) -> Self {
        Self {
            size,
            permits: Arc::new(Semaphore::new(size)),
            verifications: AtomicU64::new(0),
        }
    }

    pub fn size(&self) -> usize {
        self.size
    }

    pub fn available(&self) -> usize {
        self.permits.available_permits()
    }

    pub fn verifications(&self) -> u64 {
        self.verifications.load(Ordering::Relaxed)
    }

    pub fn try_acquire(&self) -> Result<HashPermit, u64> {
        self.permits
            .clone()
            .try_acquire_owned()
            .map(|_permit| HashPermit { _permit })
            .map_err(|_| FULL_RETRY_AFTER_SECS)
    }

    pub async fn verify(&self, permit: &HashPermit, hash: String, password: String) -> bool {
        let _ = permit;
        self.verifications.fetch_add(1, Ordering::Relaxed);
        tokio::task::spawn_blocking(move || crate::accounts::verify_password(&hash, &password))
            .await
            .unwrap_or(false)
    }

    pub async fn burn(&self, permit: &HashPermit, password: String) {
        let _ = permit;
        self.verifications.fetch_add(1, Ordering::Relaxed);
        let _ =
            tokio::task::spawn_blocking(move || crate::accounts::burn_password_check(&password))
                .await;
    }
}

pub struct FloodLog {
    budget: u32,
    window: Duration,
    state: Mutex<FloodState>,
}

struct FloodState {
    started: Instant,
    logged: u32,
    suppressed: u64,
}

pub enum Flood {
    Log,
    Suppressed,
}

impl FloodLog {
    pub fn new(budget: u32, window: Duration) -> Self {
        Self {
            budget,
            window,
            state: Mutex::new(FloodState {
                started: Instant::now(),
                logged: 0,
                suppressed: 0,
            }),
        }
    }

    pub fn hit(&self, what: &str) -> Flood {
        self.hit_at(what, Instant::now()).0
    }

    pub fn hit_at(&self, what: &str, now: Instant) -> (Flood, Option<u64>) {
        let mut st = self.state.lock().unwrap();
        let mut summary = None;
        if now.saturating_duration_since(st.started) >= self.window {
            if st.suppressed > 0 {
                summary = Some(st.suppressed);
                log::warn!(
                    "{what} summary: {} more in the last window, not logged individually",
                    st.suppressed
                );
            }
            *st = FloodState {
                started: now,
                logged: 0,
                suppressed: 0,
            };
        }
        if st.logged < self.budget {
            st.logged += 1;
            (Flood::Log, summary)
        } else {
            st.suppressed += 1;
            (Flood::Suppressed, summary)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn permits_release_on_drop() {
        let g = HashGate::new(2);
        let a = g.try_acquire().unwrap();
        let b = g.try_acquire().unwrap();
        assert_eq!(g.try_acquire().err(), Some(FULL_RETRY_AFTER_SECS));
        drop(a);
        assert!(g.try_acquire().is_ok());
        drop(b);
        assert_eq!(g.available(), 2);
    }

    #[test]
    fn default_concurrency_fits_the_memory_budget() {
        let n = default_concurrency();
        assert!((1..=MAX_HASH_CONCURRENCY).contains(&n));
        let worst_mib = MAX_HASH_CONCURRENCY as u32 * crate::accounts::ARGON2_MEMORY_KIB / 1024;
        assert!(worst_mib <= 256, "{worst_mib} MiB of argon2 state");
    }

    #[test]
    fn flood_log_suppresses_past_the_budget_and_summarises() {
        let f = FloodLog::new(2, Duration::from_secs(60));
        let t = Instant::now();
        assert!(matches!(f.hit_at("x", t).0, Flood::Log));
        assert!(matches!(f.hit_at("x", t).0, Flood::Log));
        for _ in 0..5 {
            assert!(matches!(f.hit_at("x", t).0, Flood::Suppressed));
        }
        let (first, summary) = f.hit_at("x", t + Duration::from_secs(61));
        assert!(matches!(first, Flood::Log));
        assert_eq!(summary, Some(5));
    }
}
