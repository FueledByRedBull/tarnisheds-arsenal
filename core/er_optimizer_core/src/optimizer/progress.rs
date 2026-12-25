use super::*;

#[derive(Clone, Copy, Debug)]
pub(super) struct ProgressEmitState {
    pub(super) last_checked: u64,
    pub(super) last_at: Instant,
}

pub(super) trait SearchProgress {
    fn advance(
        &mut self,
        checked_delta: u64,
        eligible_delta: u64,
        best_score: Option<f32>,
    ) -> Result<(), SearchError>;
    #[cfg(test)]
    fn is_cancelled(&self) -> bool;
    fn poll(&mut self) -> Result<(), SearchError>;
    fn finish(&mut self) -> Result<(), SearchError> {
        Ok(())
    }
}

/// Raises `best` to `score` when it is higher; scores are only compared, never summed.
fn raise_best_score(best: &mut Option<f32>, score: Option<f32>) {
    if let Some(score) = score
        && best.is_none_or(|current| score > current)
    {
        *best = Some(score);
    }
}

pub(super) const PARALLEL_PROGRESS_BATCH: u64 = 8_192;
pub(super) const PROGRESS_POLL_BATCH: u32 = 1_024;
pub(super) const PROGRESS_MIN_INTERVAL: Duration = Duration::from_millis(100);

pub(super) enum SerialCallback<'a> {
    Borrowed(&'a mut (dyn FnMut(ProgressSnapshot) + 'a)),
    #[cfg(test)]
    Owned(Box<dyn FnMut(ProgressSnapshot) + 'a>),
}

impl SerialCallback<'_> {
    #[inline]
    fn call(&mut self, snapshot: ProgressSnapshot) {
        match self {
            Self::Borrowed(callback) => callback(snapshot),
            #[cfg(test)]
            Self::Owned(callback) => callback(snapshot),
        }
    }
}

pub(super) enum SerialShouldContinue<'a> {
    Borrowed(&'a (dyn Fn() -> bool + 'a)),
    #[cfg(test)]
    Owned(Box<dyn Fn() -> bool + 'a>),
}

impl SerialShouldContinue<'_> {
    #[inline]
    fn check(&self) -> bool {
        match self {
            Self::Borrowed(should_continue) => should_continue(),
            #[cfg(test)]
            Self::Owned(should_continue) => should_continue(),
        }
    }
}

pub(super) enum ParallelCallback<'a> {
    Borrowed(&'a mut (dyn FnMut(ProgressSnapshot) + Send + 'a)),
    #[cfg(test)]
    Owned(Box<dyn FnMut(ProgressSnapshot) + Send + 'a>),
}

impl ParallelCallback<'_> {
    #[inline]
    fn call(&mut self, snapshot: ProgressSnapshot) {
        match self {
            Self::Borrowed(callback) => callback(snapshot),
            #[cfg(test)]
            Self::Owned(callback) => callback(snapshot),
        }
    }
}

pub(super) enum ParallelShouldContinue<'a> {
    Borrowed(&'a (dyn Fn() -> bool + Sync + 'a)),
    #[cfg(test)]
    Owned(Box<dyn Fn() -> bool + Send + Sync + 'a>),
}

impl ParallelShouldContinue<'_> {
    #[inline]
    fn check(&self) -> bool {
        match self {
            Self::Borrowed(should_continue) => should_continue(),
            #[cfg(test)]
            Self::Owned(should_continue) => should_continue(),
        }
    }
}

/// `should_continue` is read at every poll; `callback` only receives throttled snapshots.
pub(super) struct SerialSearchProgress<'a> {
    pub(super) total: u64,
    pub(super) checked: u64,
    pub(super) eligible: u64,
    pub(super) best_score: Option<f32>,
    pub(super) started: Instant,
    pub(super) progress_every: u64,
    pub(super) last_emit: ProgressEmitState,
    pub(super) callback: SerialCallback<'a>,
    pub(super) should_continue: SerialShouldContinue<'a>,
    pub(super) cancelled: bool,
    pub(super) poll_count: u32,
}

impl<'a> SerialSearchProgress<'a> {
    pub(super) fn from_refs(
        total: u64,
        progress_every: u64,
        callback: &'a mut (dyn FnMut(ProgressSnapshot) + 'a),
        should_continue: &'a (dyn Fn() -> bool + 'a),
    ) -> Self {
        let started = Instant::now();
        Self {
            total,
            checked: 0,
            eligible: 0,
            best_score: None,
            started,
            progress_every,
            last_emit: ProgressEmitState {
                last_checked: 0,
                last_at: started,
            },
            callback: SerialCallback::Borrowed(callback),
            should_continue: SerialShouldContinue::Borrowed(should_continue),
            cancelled: false,
            poll_count: 0,
        }
    }

    #[cfg(test)]
    pub(super) fn new<F, C>(
        total: u64,
        progress_every: u64,
        callback: F,
        should_continue: C,
    ) -> Self
    where
        F: FnMut(ProgressSnapshot) + 'a,
        C: Fn() -> bool + 'a,
    {
        let started = Instant::now();
        Self {
            total,
            checked: 0,
            eligible: 0,
            best_score: None,
            started,
            progress_every,
            last_emit: ProgressEmitState {
                last_checked: 0,
                last_at: started,
            },
            callback: SerialCallback::Owned(Box::new(callback)),
            should_continue: SerialShouldContinue::Owned(Box::new(should_continue)),
            cancelled: false,
            poll_count: 0,
        }
    }

    fn check_cancel(&mut self) -> Result<(), SearchError> {
        if self.cancelled || !self.should_continue.check() {
            self.cancelled = true;
            return Err(SearchError::Cancelled);
        }
        Ok(())
    }

    pub(super) fn emit_initial(&mut self) -> Result<(), SearchError> {
        self.emit()
    }

    pub(super) fn emit_final(&mut self) -> Result<(), SearchError> {
        self.emit()
    }

    pub(super) fn emit_if_due(&mut self, ignore_count_threshold: bool) -> Result<(), SearchError> {
        if self.progress_every == 0 {
            return Ok(());
        }
        if !ignore_count_threshold
            && self.checked.saturating_sub(self.last_emit.last_checked) < self.progress_every
        {
            return Ok(());
        }
        if self.last_emit.last_at.elapsed() < PROGRESS_MIN_INTERVAL {
            return Ok(());
        }
        self.emit()
    }

    pub(super) fn emit(&mut self) -> Result<(), SearchError> {
        let snapshot = ProgressSnapshot {
            checked: self.checked,
            total: self.total,
            eligible: self.eligible,
            best_score: self.best_score.unwrap_or(0.0),
            elapsed_ms: self.started.elapsed().as_millis() as u64,
        };
        self.callback.call(snapshot);
        self.last_emit = ProgressEmitState {
            last_checked: self.checked,
            last_at: Instant::now(),
        };
        self.check_cancel()
    }
}

impl SearchProgress for SerialSearchProgress<'_> {
    fn advance(
        &mut self,
        checked_delta: u64,
        eligible_delta: u64,
        best_score: Option<f32>,
    ) -> Result<(), SearchError> {
        self.checked = self.checked.saturating_add(checked_delta);
        self.eligible = self.eligible.saturating_add(eligible_delta);
        raise_best_score(&mut self.best_score, best_score);
        self.check_cancel()?;
        self.emit_if_due(false)
    }

    #[cfg(test)]
    fn is_cancelled(&self) -> bool {
        self.cancelled
    }

    fn poll(&mut self) -> Result<(), SearchError> {
        self.check_cancel()?;
        if self.progress_every == 0 {
            return Ok(());
        }
        self.poll_count = self.poll_count.saturating_add(1);
        if self.poll_count < PROGRESS_POLL_BATCH {
            return Ok(());
        }
        self.poll_count = 0;
        self.emit_if_due(true)
    }
}

pub(super) struct ParallelSearchProgress<'a> {
    pub(super) total: u64,
    pub(super) checked: AtomicU64,
    pub(super) eligible: AtomicU64,
    pub(super) cancelled: AtomicBool,
    pub(super) best_score: Mutex<Option<f32>>,
    pub(super) started: Instant,
    pub(super) progress_every: u64,
    pub(super) last_emit: Mutex<ProgressEmitState>,
    pub(super) callback: Mutex<ParallelCallback<'a>>,
    pub(super) should_continue: ParallelShouldContinue<'a>,
}

impl<'a> ParallelSearchProgress<'a> {
    pub(super) fn from_refs(
        total: u64,
        progress_every: u64,
        callback: &'a mut (dyn FnMut(ProgressSnapshot) + Send + 'a),
        should_continue: &'a (dyn Fn() -> bool + Sync + 'a),
    ) -> Self {
        let started = Instant::now();
        Self {
            total,
            checked: AtomicU64::new(0),
            eligible: AtomicU64::new(0),
            cancelled: AtomicBool::new(false),
            best_score: Mutex::new(None),
            started,
            progress_every,
            last_emit: Mutex::new(ProgressEmitState {
                last_checked: 0,
                last_at: started,
            }),
            callback: Mutex::new(ParallelCallback::Borrowed(callback)),
            should_continue: ParallelShouldContinue::Borrowed(should_continue),
        }
    }

    #[cfg(test)]
    pub(super) fn new<F, C>(
        total: u64,
        progress_every: u64,
        callback: F,
        should_continue: C,
    ) -> Self
    where
        F: FnMut(ProgressSnapshot) + Send + 'a,
        C: Fn() -> bool + Send + Sync + 'a,
    {
        let started = Instant::now();
        Self {
            total,
            checked: AtomicU64::new(0),
            eligible: AtomicU64::new(0),
            cancelled: AtomicBool::new(false),
            best_score: Mutex::new(None),
            started,
            progress_every,
            last_emit: Mutex::new(ProgressEmitState {
                last_checked: 0,
                last_at: started,
            }),
            callback: Mutex::new(ParallelCallback::Owned(Box::new(callback))),
            should_continue: ParallelShouldContinue::Owned(Box::new(should_continue)),
        }
    }

    pub(super) fn check_cancel(&self) -> Result<(), SearchError> {
        if self.cancelled.load(Ordering::Relaxed) || !self.should_continue.check() {
            self.cancelled.store(true, Ordering::Relaxed);
            return Err(SearchError::Cancelled);
        }
        Ok(())
    }

    pub(super) fn record(
        &self,
        checked_delta: u64,
        eligible_delta: u64,
        best_score: Option<f32>,
        force: bool,
    ) -> Result<(), SearchError> {
        if checked_delta > 0 {
            self.checked.fetch_add(checked_delta, Ordering::Relaxed);
        }
        if eligible_delta > 0 {
            self.eligible.fetch_add(eligible_delta, Ordering::Relaxed);
        }
        if best_score.is_some() {
            let mut guard = self
                .best_score
                .lock()
                .map_err(|_| "failed to lock progress best score".to_string())?;
            raise_best_score(&mut guard, best_score);
        }
        self.emit_if_due(force, false)
    }

    pub(super) fn emit_initial(&self) -> Result<(), SearchError> {
        self.emit_if_due(true, false)
    }

    pub(super) fn emit_final(&self) -> Result<(), SearchError> {
        self.emit_if_due(true, false)
    }

    pub(super) fn emit_if_due(
        &self,
        force: bool,
        ignore_count_threshold: bool,
    ) -> Result<(), SearchError> {
        if !force {
            self.check_cancel()?;
            if self.progress_every == 0 {
                return Ok(());
            }
            let mut emit_guard = self
                .last_emit
                .lock()
                .map_err(|_| "failed to lock progress emit state".to_string())?;
            let checked = self.checked.load(Ordering::Relaxed);
            if !ignore_count_threshold
                && checked.saturating_sub(emit_guard.last_checked) < self.progress_every
            {
                return Ok(());
            }
            if emit_guard.last_at.elapsed() < PROGRESS_MIN_INTERVAL {
                return Ok(());
            }
            *emit_guard = ProgressEmitState {
                last_checked: checked,
                last_at: Instant::now(),
            };
        } else {
            let mut emit_guard = self
                .last_emit
                .lock()
                .map_err(|_| "failed to lock progress emit state".to_string())?;
            *emit_guard = ProgressEmitState {
                last_checked: self.checked.load(Ordering::Relaxed),
                last_at: Instant::now(),
            };
        }

        {
            let mut callback = self
                .callback
                .lock()
                .map_err(|_| "failed to lock progress callback".to_string())?;
            // Capture after acquiring delivery order so a delayed emitter cannot
            // send an older snapshot after a newer worker's notification.
            let best_score = self
                .best_score
                .lock()
                .map_err(|_| "failed to lock progress best score".to_string())?
                .unwrap_or(0.0);
            let eligible = self.eligible.load(Ordering::Relaxed);
            let snapshot = ProgressSnapshot {
                checked: self.checked.load(Ordering::Relaxed),
                total: self.total,
                eligible,
                best_score,
                elapsed_ms: self.started.elapsed().as_millis() as u64,
            };
            callback.call(snapshot);
        }
        self.check_cancel()
    }

    pub(super) fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Relaxed)
    }
}

pub(super) struct ParallelLocalProgress<'a> {
    pub(super) shared: Arc<ParallelSearchProgress<'a>>,
    pub(super) checked: u64,
    pub(super) eligible: u64,
    pub(super) best_score: Option<f32>,
    pub(super) poll_count: u32,
}

impl<'a> ParallelLocalProgress<'a> {
    pub(super) fn new(shared: Arc<ParallelSearchProgress<'a>>) -> Self {
        Self {
            shared,
            checked: 0,
            eligible: 0,
            best_score: None,
            poll_count: 0,
        }
    }

    pub(super) fn flush(&mut self, force: bool) -> Result<(), SearchError> {
        if self.checked == 0 && self.eligible == 0 && self.best_score.is_none() && !force {
            return Ok(());
        }
        let checked = self.checked;
        let eligible = self.eligible;
        let best_score = self.best_score;
        self.checked = 0;
        self.eligible = 0;
        self.best_score = None;
        self.shared.record(checked, eligible, best_score, force)
    }
}

impl SearchProgress for ParallelLocalProgress<'_> {
    fn advance(
        &mut self,
        checked_delta: u64,
        eligible_delta: u64,
        best_score: Option<f32>,
    ) -> Result<(), SearchError> {
        self.checked = self.checked.saturating_add(checked_delta);
        self.eligible = self.eligible.saturating_add(eligible_delta);
        raise_best_score(&mut self.best_score, best_score);
        self.shared.check_cancel()?;
        if self.checked >= PARALLEL_PROGRESS_BATCH {
            self.flush(false)?;
        }
        Ok(())
    }

    #[cfg(test)]
    fn is_cancelled(&self) -> bool {
        self.shared.is_cancelled()
    }

    fn poll(&mut self) -> Result<(), SearchError> {
        self.shared.check_cancel()?;
        if self.shared.progress_every == 0 {
            return Ok(());
        }
        self.poll_count = self.poll_count.saturating_add(1);
        if self.poll_count < PROGRESS_POLL_BATCH {
            return Ok(());
        }
        self.poll_count = 0;
        self.flush(false)?;
        self.shared.emit_if_due(false, true)
    }

    fn finish(&mut self) -> Result<(), SearchError> {
        self.flush(false)
    }
}

#[cfg(test)]
mod parallel_progress_tests {
    use super::*;

    #[test]
    fn callback_reads_progress_after_waiting_for_previous_delivery() {
        let delivered = Arc::new(AtomicU64::new(0));
        let observed = Arc::clone(&delivered);
        let progress = Arc::new(ParallelSearchProgress::new(
            2,
            1,
            move |snapshot: ProgressSnapshot| observed.store(snapshot.checked, Ordering::Relaxed),
            || true,
        ));
        // Hold the callback while a worker prepares a notification. More work
        // finishes before delivery, so that notification must not be obsolete.
        let delivery = progress.callback.lock().unwrap();
        let worker_progress = Arc::clone(&progress);
        let worker = std::thread::spawn(move || worker_progress.record(1, 1, None, true));
        let deadline = Instant::now() + Duration::from_secs(5);
        while progress.last_emit.lock().unwrap().last_checked != 1 {
            assert!(Instant::now() < deadline, "worker did not reach delivery");
            std::thread::yield_now();
        }
        progress.checked.fetch_add(1, Ordering::Relaxed);
        progress.eligible.fetch_add(1, Ordering::Relaxed);
        drop(delivery);
        worker.join().unwrap().unwrap();
        assert_eq!(delivered.load(Ordering::Relaxed), 2);
    }
}
