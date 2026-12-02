use cloudleaf_translation::{TranslationCancellation, TranslationError};
use cloudleaf_translation_ipc::CooperationMetrics;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant};

const LEASE_MS: u64 = 24;
const STEP: Duration = Duration::from_millis(1);
const TOTAL: Duration = Duration::from_millis(24);

pub(crate) struct InputActivity {
    epoch: Instant,
    until_ms: AtomicU64,
    hints: AtomicU64,
}

impl InputActivity {
    pub(crate) fn new() -> Self {
        Self {
            epoch: Instant::now(),
            until_ms: AtomicU64::new(0),
            hints: AtomicU64::new(0),
        }
    }

    pub(crate) fn pulse(&self) {
        let now = self.epoch.elapsed().as_millis() as u64;
        self.hints.fetch_add(1, Ordering::Relaxed);
        self.until_ms
            .store(now.saturating_add(LEASE_MS), Ordering::Release);
    }

    pub(crate) fn request(&self) -> RequestCooperation<'_> {
        RequestCooperation {
            activity: self,
            start_hints: self.hints.load(Ordering::Relaxed),
            wait: Duration::ZERO,
            max: Duration::ZERO,
            yields: 0,
        }
    }
}

pub(crate) struct RequestCooperation<'a> {
    activity: &'a InputActivity,
    start_hints: u64,
    wait: Duration,
    max: Duration,
    yields: u32,
}

impl RequestCooperation<'_> {
    pub(crate) fn at_boundary(
        &mut self,
        cancellation: &TranslationCancellation,
    ) -> Result<(), TranslationError> {
        cancellation.check()?;
        let budget = TOTAL.saturating_sub(self.wait);
        let until = self.activity.until_ms.load(Ordering::Acquire);
        if budget.is_zero() || self.activity.epoch.elapsed().as_millis() >= u128::from(until) {
            return Ok(());
        }
        let interval = budget.min(STEP).min(cancellation.remaining());
        if !interval.is_zero() {
            let start = Instant::now();
            thread::sleep(interval);
            let actual = start.elapsed();
            self.wait += actual;
            self.max = self.max.max(actual);
            self.yields += 1;
        }
        cancellation.check()
    }

    pub(crate) fn metrics(&self) -> CooperationMetrics {
        CooperationMetrics {
            hints_observed: self
                .activity
                .hints
                .load(Ordering::Relaxed)
                .saturating_sub(self.start_hints),
            yields: self.yields,
            cumulative_wait_ns: self.wait.as_nanos() as u64,
            max_wait_ns: self.max.as_nanos() as u64,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn activity_can_delay_a_boundary_but_never_consume_an_unbounded_budget() {
        let activity = InputActivity::new();
        let mut request = activity.request();
        let cancellation = TranslationCancellation::new(Duration::from_secs(1));
        request.at_boundary(&cancellation).unwrap();
        assert_eq!(request.metrics().yields, 0);

        for _ in 0..40 {
            activity.pulse();
            request.at_boundary(&cancellation).unwrap();
        }
        let after = request.metrics();
        assert!(after.yields > 0 && after.yields <= 24);
        assert_eq!(after.hints_observed, 40);
        assert!(after.cumulative_wait_ns >= TOTAL.as_nanos() as u64);
        assert!(after.cumulative_wait_ns <= TOTAL.as_nanos() as u64 + after.max_wait_ns);

        cancellation.cancel();
        assert!(matches!(
            request.at_boundary(&cancellation),
            Err(TranslationError::Cancelled)
        ));
        assert_eq!(request.metrics(), after);
    }
}
