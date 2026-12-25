use std::time::Duration;

#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Instant(std::time::Instant);

#[cfg(not(target_arch = "wasm32"))]
impl Instant {
    #[inline]
    pub fn now() -> Self {
        Self(std::time::Instant::now())
    }

    #[inline]
    pub fn elapsed(&self) -> Duration {
        self.0.elapsed()
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl std::ops::Add<Duration> for Instant {
    type Output = Self;

    #[inline]
    fn add(self, rhs: Duration) -> Self {
        Self(self.0 + rhs)
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl std::ops::Sub<Duration> for Instant {
    type Output = Self;

    #[inline]
    fn sub(self, rhs: Duration) -> Self {
        Self(self.0 - rhs)
    }
}

#[cfg(target_arch = "wasm32")]
static WASM_CLOCK_MS: std::sync::OnceLock<fn() -> f64> = std::sync::OnceLock::new();

/// Installs the monotonic millisecond clock used on `wasm32` targets.
///
/// The first call wins; subsequent calls are ignored. When unset, `Instant::now()`
/// reads `0.0` ms so callers never panic.
#[cfg(target_arch = "wasm32")]
pub fn set_wasm_clock_ms(clock: fn() -> f64) {
    let _ = WASM_CLOCK_MS.set(clock);
}

#[cfg(target_arch = "wasm32")]
fn wasm_now_ms() -> f64 {
    WASM_CLOCK_MS.get().map_or(0.0, |clock| {
        let ms = clock();
        if ms.is_finite() { ms } else { 0.0 }
    })
}

#[cfg(target_arch = "wasm32")]
#[derive(Clone, Copy, Debug, PartialEq, PartialOrd)]
pub struct Instant(f64);

#[cfg(target_arch = "wasm32")]
impl Instant {
    #[inline]
    pub fn now() -> Self {
        Self(wasm_now_ms())
    }

    #[inline]
    pub fn elapsed(&self) -> Duration {
        let delta_ms = wasm_now_ms() - self.0;
        if delta_ms.is_finite() && delta_ms > 0.0 {
            Duration::try_from_secs_f64(delta_ms / 1_000.0).unwrap_or(Duration::MAX)
        } else {
            Duration::ZERO
        }
    }
}

#[cfg(target_arch = "wasm32")]
impl std::ops::Add<Duration> for Instant {
    type Output = Self;

    #[inline]
    fn add(self, rhs: Duration) -> Self {
        Self(self.0 + rhs.as_secs_f64() * 1_000.0)
    }
}

#[cfg(target_arch = "wasm32")]
impl std::ops::Sub<Duration> for Instant {
    type Output = Self;

    #[inline]
    fn sub(self, rhs: Duration) -> Self {
        Self(self.0 - rhs.as_secs_f64() * 1_000.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn instant_elapsed_and_arithmetic_work() {
        let start = Instant::now();
        let later = start + Duration::from_secs(5);
        assert!(later >= start);
        assert!(start < later);
        assert_eq!(later - Duration::from_secs(5), start);
        let _ = start.elapsed();
    }
}
