//! Server stats: load, memory and disk of a connected Linux server.
//!
//! One fixed, read-only command (nothing from the frontend or the session is
//! in it). The answer is server output and is parsed strictly: anything that
//! does not fit is left out.

use std::sync::Arc;

use serde::Serialize;
use tauri::{State, Window};

use super::error::{AppError, AppResult, ErrorCode};
use super::types::Id;
use super::validate as v;
use crate::app::AppCore;

/// `sh -c` so that it works whatever the login shell is. `df` on `/` only: a
/// hung network mount elsewhere must not block it.
const COMMAND: &str = "sh -c 'export LC_ALL=C; cat /proc/loadavg /proc/uptime; head -n 1 /proc/stat; grep -c ^processor /proc/cpuinfo; grep -E \"^Mem(Total|Available):\" /proc/meminfo; df -Pk / | tail -n 1' 2>/dev/null";
const MAX_OUTPUT: usize = 4096;

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HostStats {
    /// Percent, since the previous call; absent on the first.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cpu: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub load: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cores: Option<u32>,
    /// Bytes, as all sizes here.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mem_used: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mem_total: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub disk_used: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub disk_total: Option<u64>,
    /// Seconds.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub uptime: Option<u64>,
}

/// CPU time counters: (busy, total).
pub type CpuTimes = (u64, u64);

fn parse(out: &str) -> (HostStats, Option<CpuTimes>) {
    let mut s = HostStats::default();
    let mut cpu = None;
    let mut available = None;
    let kib = |v: Option<&str>| v?.parse::<u64>().ok()?.checked_mul(1024);
    let finite = |v: Option<&str>| {
        v?.parse::<f64>()
            .ok()
            .filter(|n| n.is_finite() && *n >= 0.0)
    };
    for line in out.lines() {
        let f: Vec<&str> = line.split_whitespace().collect();
        match f.as_slice() {
            // user nice system idle iowait irq softirq steal
            ["cpu", rest @ ..] if rest.len() >= 4 => {
                let n: Vec<u64> = rest.iter().take(8).filter_map(|x| x.parse().ok()).collect();
                let total = n.iter().fold(0u64, |a, b| a.saturating_add(*b));
                let idle = n
                    .get(3)
                    .copied()
                    .unwrap_or(0)
                    .saturating_add(n.get(4).copied().unwrap_or(0));
                cpu = Some((total.saturating_sub(idle), total));
            }
            ["MemTotal:", n, ..] => s.mem_total = kib(Some(n)),
            ["MemAvailable:", n, ..] => available = kib(Some(n)),
            // 1-min 5-min 15-min running/total last-pid
            [one, _, _, procs, _] if procs.contains('/') => s.load = finite(Some(one)),
            [up, _] => s.uptime = finite(Some(up)).map(|n| n as u64),
            [n] => s.cores = n.parse().ok().filter(|n| (1..=65_536).contains(n)),
            // filesystem size used available percent mount
            [_, size, used, _, percent, _] if percent.ends_with('%') => {
                s.disk_total = kib(Some(size));
                s.disk_used = kib(Some(used));
            }
            _ => {}
        }
    }
    s.mem_used = s.mem_total.zip(available).map(|(t, a)| t.saturating_sub(a));
    (s, cpu)
}

fn percent(before: CpuTimes, now: CpuTimes) -> Option<u8> {
    let total = now.1.checked_sub(before.1).filter(|t| *t > 0)?;
    let busy = now.0.checked_sub(before.0)?.min(total);
    u8::try_from(u128::from(busy) * 100 / u128::from(total)).ok()
}

pub async fn conn_stats_impl(
    core: &Arc<AppCore>,
    owner: &str,
    connection_id: Id,
) -> AppResult<HostStats> {
    let id = v::id("connectionId", &connection_id)?;
    let conn = core.registry.conn(owner, &id)?;
    let (out, _) = conn.conn.exec_capture(COMMAND, MAX_OUTPUT).await?;
    let (mut stats, cpu) = parse(&String::from_utf8_lossy(&out));
    if stats == HostStats::default() {
        return Err(AppError::new(
            ErrorCode::Unsupported,
            "This server does not report load and memory.",
        ));
    }
    if let Some(now) = cpu {
        stats.cpu = conn.swap_cpu(now).and_then(|before| percent(before, now));
    }
    Ok(stats)
}

#[tauri::command]
pub async fn conn_stats(
    core: State<'_, Arc<AppCore>>,
    window: Window,
    connection_id: Id,
) -> AppResult<HostStats> {
    conn_stats_impl(&core, window.label(), connection_id).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_a_linux_server() {
        let (s, cpu) = parse(
            "0.52 0.58 0.59 1/467 12345\n86400.55 100.00\ncpu  100 0 50 800 50 0 0 0 0 0\n8\nMemTotal:       1000 kB\nMemAvailable:    400 kB\n/dev/sda1 2000 500 1500 25% /\n",
        );
        assert_eq!(s.load, Some(0.52));
        assert_eq!(s.uptime, Some(86400));
        assert_eq!(s.cores, Some(8));
        assert_eq!(
            (s.mem_used, s.mem_total),
            (Some(600 * 1024), Some(1000 * 1024))
        );
        assert_eq!(
            (s.disk_used, s.disk_total),
            (Some(500 * 1024), Some(2000 * 1024))
        );
        assert_eq!(cpu, Some((150, 1000)));
        assert_eq!(percent((150, 1000), (200, 1100)), Some(50));
        assert_eq!(percent((150, 1000), (100, 900)), None, "counters went back");
        assert_eq!(percent((1, 1), (1, 1)), None);
    }

    #[test]
    fn nonsense_is_left_out() {
        for junk in [
            "",
            "sh: not found",
            "MemTotal: 99999999999999999999 kB\nMemAvailable: -5 kB",
            "inf NaN 1 1/2 3\nNaN 1\n0",
            "\u{1b}[2J x x x 5% y\ncpu a b c d",
        ] {
            let (s, _) = parse(junk);
            assert_eq!(s, HostStats::default(), "{junk:?}");
        }
        let (s, _) = parse("MemTotal: 5 kB\nMemAvailable: 9 kB");
        assert_eq!(s.mem_used, Some(0));
    }
}
