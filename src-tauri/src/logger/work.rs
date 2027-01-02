//! One bounded background sample per active work window. No idle wakeup.
use mesh_talk_core::storage::work_summary::{self, Summary};
use std::{
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Instant,
};

pub(super) const TARGET: &str = "mesh_talk::host_work";
static LAST: Mutex<Option<Sample>> = Mutex::new(None);
static BUSY: AtomicBool = AtomicBool::new(false);
static DETAIL_WINDOWS: AtomicU64 = AtomicU64::new(0);
static SKIPPED: AtomicU64 = AtomicU64::new(0);

struct Sample {
    at: Instant,
    cpu: Option<u64>,
    disk: Option<u64>,
    io: Option<u64>,
}

impl Sample {
    fn now() -> Self {
        let totals = crate::diagnostics::host_work_totals();
        Self {
            at: Instant::now(),
            cpu: totals.map(|v| v.0),
            disk: totals.and_then(|v| v.1),
            io: totals.and_then(|v| v.2),
        }
    }
}

pub(super) fn install() {
    *LAST.lock().unwrap_or_else(|e| e.into_inner()) = Some(Sample::now());
    if std::env::var("MESH_TALK_DB_SITES").as_deref() == Ok("1") {
        DETAIL_WINDOWS.store(30, Ordering::Relaxed);
        work_summary::install_with_site_budget(schedule, Some(&DETAIL_WINDOWS));
    } else {
        work_summary::install(schedule);
    }
}

fn schedule(summary: Summary) {
    if BUSY.swap(true, Ordering::AcqRel) {
        SKIPPED.fetch_add(1, Ordering::Relaxed);
        return;
    }
    tauri::async_runtime::spawn_blocking(move || {
        struct Reset;
        impl Drop for Reset {
            fn drop(&mut self) {
                BUSY.store(false, Ordering::Release);
            }
        }
        let _reset = Reset;
        let now = Sample::now();
        let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
        let Some(previous) = last.as_ref() else {
            return;
        };
        let elapsed = now.at.duration_since(previous.at).as_millis();
        let cpu = delta(now.cpu, previous.cpu);
        let pct = cpu
            .filter(|_| elapsed > 0)
            .map(|v| format!("{:.2}", 100.0 * v as f64 / elapsed as f64))
            .unwrap_or_else(|| "unknown".into());
        let disk = delta(now.disk, previous.disk);
        let io = delta(now.io, previous.io);
        *last = Some(now);
        drop(last);
        let skipped = SKIPPED.swap(0, Ordering::Relaxed);
        let logger = log::logger();
        let metadata = log::Metadata::builder()
            .level(log::Level::Info)
            .target(TARGET)
            .build();
        if logger.enabled(&metadata) {
            let details = DETAIL_WINDOWS
                .try_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_sub(1))
                .ok()
                .map(|id| (id, summary.site_details()));
            let suffix = match &details {
                Some((id, (pages, omitted))) => format!(
                    " site_window={id} site_parts={} site_unlisted={omitted}",
                    pages.len()
                ),
                None => String::new(),
            };
            logger.log(&log::Record::builder().metadata(metadata.clone()).args(format_args!("host_work_v1 host_window_ms={elapsed} cpu_ms={} cpu_pct={pct} disk_write_bytes={} io_write_bytes={} skipped_windows={skipped}{suffix} {summary}",show(cpu),show(disk),show(io))).build());
            if let Some((id, (pages, _))) = details {
                // Keep the ordinary summary intact. The first 6 KiB detail
                // page has room for the bounded pager ranking and host prefix.
                let pager = format!(" {}", summary.pager_details());
                for (index, page) in pages.iter().enumerate() {
                    let suffix = if index == 0 { pager.as_str() } else { "" };
                    logger.log(
                        &log::Record::builder()
                            .metadata(metadata.clone())
                            .args(format_args!(
                                "host_sites_v1 site_window={id} part={index} site_calls=[{page}]{suffix}"
                            ))
                            .build(),
                    );
                }
            }
        }
    });
}

fn delta(now: Option<u64>, before: Option<u64>) -> Option<u64> {
    now?.checked_sub(before?)
}
fn show(value: Option<u64>) -> String {
    value
        .map(|v| v.to_string())
        .unwrap_or_else(|| "unknown".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn missing_or_reset_counters_are_not_zero() {
        assert_eq!(show(delta(Some(5), Some(5))), "0");
        assert_eq!(show(delta(Some(9), Some(5))), "4");
        for counters in [(Some(1), None), (None, Some(1)), (Some(1), Some(2))] {
            assert_eq!(show(delta(counters.0, counters.1)), "unknown");
        }
    }
}
