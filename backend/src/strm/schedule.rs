//! STRM 调度时间计算、网盘节流与后台调度循环。
use chrono::{DateTime, Datelike, Duration as ChronoDuration, Local, NaiveDate, NaiveDateTime, NaiveTime, TimeZone, Utc};
use std::time::Duration;
use super::*;

// ============================ 调度时间计算 ============================

/// 返回 `now` 之前（含）最近一次计划执行时间；manual 返回 None。
pub fn prev_scheduled_at(
    mode: &str,
    hour: u32,
    minute: u32,
    weekday: u32,
    day: u32,
    now: NaiveDateTime,
) -> Option<NaiveDateTime> {
    let t = NaiveTime::from_hms_opt(hour, minute, 0)?;
    let today = now.date();
    match mode {
        "daily" => {
            let cand = today.and_time(t);
            if cand <= now {
                Some(cand)
            } else {
                Some((today - ChronoDuration::days(1)).and_time(t))
            }
        }
        "weekly" => {
            if !(1..=7).contains(&weekday) {
                return None;
            }
            let cur = today.weekday().number_from_monday();
            let mut back = (cur + 7 - weekday) % 7;
            let mut cand = (today - ChronoDuration::days(back as i64)).and_time(t);
            if cand > now {
                back += 7;
                cand = (today - ChronoDuration::days(back as i64)).and_time(t);
            }
            Some(cand)
        }
        "monthly" => {
            if !(1..=28).contains(&day) {
                return None;
            }
            let mut year = today.year();
            let mut month = today.month();
            let mut cand = NaiveDate::from_ymd_opt(year, month, day)?.and_time(t);
            if cand > now {
                if month == 1 {
                    year -= 1;
                    month = 12;
                } else {
                    month -= 1;
                }
                cand = NaiveDate::from_ymd_opt(year, month, day)?.and_time(t);
            }
            Some(cand)
        }
        _ => None,
    }
}

/// 网盘接口全局节流：任意两次网盘网络请求之间至少间隔 500ms（跨任务串行），
/// 避免实时监测或多任务并发时突发大量请求触发 115 / 123 的频控与风控。
pub(crate) async fn throttle_cloud() {
    static LAST: Mutex<Option<std::time::Instant>> = Mutex::new(None);
    let wait = {
        let mut guard = LAST.lock().unwrap_or_else(|e| e.into_inner());
        let now = std::time::Instant::now();
        let gap = Duration::from_millis(500);
        let wait = match *guard {
            Some(prev) => {
                let elapsed = now.duration_since(prev);
                if elapsed < gap {
                    gap - elapsed
                } else {
                    Duration::ZERO
                }
            }
            None => Duration::ZERO,
        };
        *guard = Some(now + wait);
        wait
    };
    if !wait.is_zero() {
        tokio::time::sleep(wait).await;
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Due {
    No,
    Realtime,
    Scheduled,
}

/// 连续失败后的额外退避秒数：60s、120s、240s… 最长 3600s（被频控/风控时越试越糟，需要冷静期）。
pub(crate) fn realtime_backoff_secs(fail_count: i32) -> i64 {
    if fail_count <= 0 {
        return 0;
    }
    let exp = (fail_count - 1).clamp(0, 6) as u32;
    (60i64 << exp).min(3600)
}

/// 判断任务当前是否应执行：
/// - 定时到点 → Scheduled（全量刷新直链）
/// - 实时监测到期 → Realtime（增量比对，未变化文件不请求网盘）
/// 实时监测受最小间隔与连续失败退避保护。
pub(crate) fn due_kind(job: &StrmJob, now_utc: DateTime<Utc>) -> Due {
    if !job.enabled {
        return Due::No;
    }
    let now_local = Local::now().naive_local();
    if let Some(prev) = prev_scheduled_at(
        &job.schedule_mode,
        job.schedule_hour.max(0) as u32,
        job.schedule_minute.max(0) as u32,
        job.schedule_weekday.max(1) as u32,
        job.schedule_day.max(1) as u32,
        now_local,
    ) {
        if let Some(prev_utc) = Local
            .from_local_datetime(&prev)
            .earliest()
            .map(|d| d.with_timezone(&Utc))
        {
            let scheduled_due = match job.last_run_at {
                Some(last) => last < prev_utc,
                None => true,
            };
            if scheduled_due {
                return Due::Scheduled;
            }
        }
    }
    if job.realtime {
        let base = job.realtime_interval_secs.max(60) as i64;
        let need = base + realtime_backoff_secs(job.fail_count);
        let elapsed = job
            .last_run_at
            .map(|t| (now_utc - t).num_seconds())
            .unwrap_or(i64::MAX);
        if elapsed >= need {
            return Due::Realtime;
        }
    }
    Due::No
}

/// 后台调度循环：每 20 秒只在本地数据库里检查一次任务（不请求网盘）；
/// 到点（全量刷新直链）或到达实时监测间隔（增量比对）才真正执行任务。
pub async fn scheduler_loop(state: AppState) {
    let mut tick = tokio::time::interval(Duration::from_secs(20));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        tick.tick().await;
        let sql = format!("SELECT {JOB_COLS} FROM strm_jobs WHERE enabled = true");
        let jobs: Vec<StrmJob> = match sqlx::query_as(&sql).fetch_all(&state.pool).await {
            Ok(v) => v,
            Err(e) => {
                tracing::warn!("strm 调度查询任务失败：{e}");
                continue;
            }
        };
        let now = Utc::now();
        for job in jobs {
            let trigger = match due_kind(&job, now) {
                Due::Scheduled => "scheduler",
                Due::Realtime => "realtime",
                Due::No => continue,
            };
            // 任务仍在运行（例如上一轮同步耗时较长）时跳过本轮调度，避免堆积无意义的冲突日志/任务
            if lock_running_set().contains(&job.id) {
                continue;
            }
            let st = state.clone();
            let jid = job.id;
            tokio::spawn(async move {
                if let Err(e) = run_job(&st, jid, trigger).await {
                    tracing::warn!("strm 任务 {jid}（{trigger}）运行失败：{e:?}");
                }
            });
        }
    }
}
