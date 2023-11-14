use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[derive(Clone, Default)]
pub struct Clock(Arc<Mutex<State>>);
#[derive(Default)]
struct State {
    paused: Option<Instant>,
    excluded: Duration,
    #[cfg(test)]
    utc_date: Option<u32>,
    #[cfg(test)]
    utc_minute: Option<u32>,
}
impl Clock {
    pub(crate) fn shares_source(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
    pub fn now(&self) -> Instant {
        let state = self.0.lock().expect("game clock poisoned");
        state.paused.unwrap_or_else(Instant::now) - state.excluded
    }
    /// Moves a paused clock forward, so a test can drive game time without the wall clock.
    #[cfg(test)]
    pub(crate) fn advance(&self, by: Duration) {
        let mut state = self.0.lock().expect("game clock poisoned");
        let at = state.paused.expect("only a paused clock is advanced");
        state.paused = Some(at + by);
    }
    /// Tests run on an ordinary day unless they choose one; replays must not change with the calendar.
    #[cfg(test)]
    pub fn utc_date(&self) -> u32 {
        let state = self.0.lock().expect("game clock poisoned");
        state.utc_date.unwrap_or(20260701)
    }
    /// The UTC calendar date as YYYYMMDD; dated game schedules compare it numerically.
    #[cfg(not(test))]
    pub fn utc_date(&self) -> u32 {
        let days = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock after 1970")
            .as_secs()
            / 86_400;
        let (year, month, day) = civil_date(days as i64);
        (year * 10_000 + month * 100 + day) as u32
    }
    #[cfg(test)]
    pub(crate) fn set_utc_date(&self, date: u32) {
        self.0.lock().expect("game clock poisoned").utc_date = Some(date);
    }
    /// Minutes since UTC midnight, for events timed within a day.
    pub fn utc_minute(&self) -> u32 {
        #[cfg(test)]
        if let Some(minute) = self.0.lock().expect("game clock poisoned").utc_minute {
            return minute;
        }
        let secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock after 1970")
            .as_secs();
        (secs % 86_400 / 60) as u32
    }
    #[cfg(test)]
    pub(crate) fn set_utc_minute(&self, minute: u32) {
        self.0.lock().expect("game clock poisoned").utc_minute = Some(minute);
    }
    pub fn paused(&self) -> bool {
        self.0.lock().expect("game clock poisoned").paused.is_some()
    }
    pub fn set_paused(&self, paused: bool) {
        let mut state = self.0.lock().expect("game clock poisoned");
        match (paused, state.paused) {
            (true, None) => state.paused = Some(Instant::now()),
            (false, Some(at)) => {
                state.excluded += at.elapsed();
                state.paused = None;
            }
            _ => {}
        }
    }
}

/// Howard Hinnant's days-to-civil conversion: https://howardhinnant.github.io/date_algorithms.html#civil_from_days
pub fn civil_date(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(month <= 2), month, day)
}
