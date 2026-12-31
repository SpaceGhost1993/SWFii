//! Date/time for Flash's Date class (Mission #6).
//!
//! Ruffle's DefaultLocaleBackend asks chrono for the host timezone. On the
//! build PC that goes through chrono's Windows API imports, which this
//! project-local windows-gnu toolchain mis-links (calling them jumps to a bad
//! address: every AVM1/AVM2 game that reads the local time crashed in the PC
//! harness - Stick RPG Complete in the corpus). The Wii has no timezone
//! setting at all: its clock holds the wall-clock time the user set in the
//! Wii Settings. So the current time is the console's clock, presented with a
//! zero UTC offset, which makes Date.getHours() etc. show exactly that clock.
//! On PC the offset is 0 (deterministic) unless WIIFLASH_TZ_OFFSET_MIN is set.
use chrono::{DateTime, FixedOffset, Utc};
use ruffle_core::backend::locale::LocaleBackend;

pub struct WiiFlashLocale {
    offset: FixedOffset,
    #[cfg(not(target_os="rvl-ios"))]
    fixed:Option<DateTime<Utc>>,
}

impl WiiFlashLocale {
    pub fn new() -> Self {
        let mins: i32 = std::env::var("WIIFLASH_TZ_OFFSET_MIN").ok().and_then(|v| v.parse().ok()).unwrap_or(0);
        let offset = FixedOffset::east_opt(mins.clamp(-14 * 60, 14 * 60) * 60).unwrap_or(FixedOffset::east_opt(0).unwrap());
        Self { offset,
            #[cfg(not(target_os="rvl-ios"))]
            fixed:std::env::var("WIIFLASH_FIXED_UTC_MICROS").ok().and_then(|v|v.parse().ok()).and_then(DateTime::from_timestamp_micros),
        }
    }
}

impl Default for WiiFlashLocale {
    fn default() -> Self {
        Self::new()
    }
}

impl LocaleBackend for WiiFlashLocale {
    fn get_current_date_time(&self) -> DateTime<Utc> {
        #[cfg(not(target_os="rvl-ios"))]
        if let Some(time)=self.fixed {
            // Mission 155 (PC harness): WIIFLASH_BENCH_UTC = the fixed date moves with the bench clock (games whose
            // animations read Date stood still with a frozen date)
            static MOVES: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
            if *MOVES.get_or_init(|| std::env::var_os("WIIFLASH_BENCH_UTC").is_some()) {
                if let Some(ms) = ruffle_core::wiiflash_profile::bench_time() {
                    return time + chrono::Duration::milliseconds(ms as i64);
                }
            }
            return time;
        }
        Utc::now()
    }

    fn get_timezone(&self) -> FixedOffset {
        self.offset
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zero_offset_and_clock() {
        let l = WiiFlashLocale { offset: FixedOffset::east_opt(0).unwrap(),fixed:None };
        assert_eq!(l.get_timezone().local_minus_utc(), 0);
        let now = Utc::now();
        assert!((l.get_current_date_time() - now).num_seconds().abs() < 5);
    }
    #[test]
    fn fixed_pc_clock_is_explicit_and_repeatable(){
        let time=DateTime::from_timestamp_micros(1700000000000001).unwrap();
        let l=WiiFlashLocale{offset:FixedOffset::east_opt(0).unwrap(),fixed:Some(time)};
        assert_eq!(l.get_current_date_time(),time);assert_eq!(l.get_current_date_time(),time);
    }
}
