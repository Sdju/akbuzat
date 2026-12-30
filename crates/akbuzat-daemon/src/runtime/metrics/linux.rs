//! Linux `/proc` process-tree metrics collector with PID-reuse protection.

use super::{default_interval_ms, now_ms, round_one_decimal, ProcBaseline};
use akbuzat_core::metrics::{AppMetrics, MetricsSource};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    fs,
    path::Path,
    time::Instant,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ProcStat {
    pub(crate) pid: u32,
    pub(crate) state: char,
    pub(crate) ppid: u32,
    pub(crate) pgrp: u32,
    pub(crate) utime: u64,
    pub(crate) stime: u64,
    pub(crate) cutime: u64,
    pub(crate) cstime: u64,
    pub(crate) starttime: u64,
    pub(crate) rss_pages: u64,
}

impl ProcStat {
    pub(crate) fn self_ticks(&self) -> u64 {
        self.utime.saturating_add(self.stime)
    }

    pub(crate) fn reaped_child_ticks(&self) -> u64 {
        self.cutime.saturating_add(self.cstime)
    }

    pub(crate) fn is_zombie(&self) -> bool {
        self.state == 'Z'
    }
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct SampleEnv {
    pub(crate) now: Instant,
    pub(crate) sampled_at_ms: u64,
    pub(crate) ticks_per_sec: u64,
    pub(crate) page_bytes: u64,
}

/// Parses a Linux `/proc/<pid>/stat` line.
///
/// Uses `rfind(')')` so process names containing spaces or parentheses are handled safely.
pub(crate) fn parse_proc_stat(pid: u32, content: &str) -> Option<ProcStat> {
    let close_paren = content.rfind(')')?;
    let rest = content.get(close_paren + 1..)?.trim_start();
    let fields: Vec<&str> = rest.split_ascii_whitespace().collect();
    if fields.len() < 22 {
        return None;
    }
    let state = fields[0].chars().next()?;
    let ppid = fields[1].parse::<u32>().ok()?;
    let pgrp = fields[2].parse::<u32>().ok()?;
    let utime = fields[11].parse::<u64>().ok()?;
    let stime = fields[12].parse::<u64>().ok()?;
    let cutime = fields[13].parse::<i64>().ok()?.max(0) as u64;
    let cstime = fields[14].parse::<i64>().ok()?.max(0) as u64;
    let starttime = fields[19].parse::<u64>().ok()?;
    let rss_pages = fields[21].parse::<i64>().ok()?.max(0) as u64;
    Some(ProcStat {
        pid,
        state,
        ppid,
        pgrp,
        utime,
        stime,
        cutime,
        cstime,
        starttime,
        rss_pages,
    })
}

fn clk_tck() -> u64 {
    let v = unsafe { libc::sysconf(libc::_SC_CLK_TCK) };
    if v > 0 {
        v as u64
    } else {
        100
    }
}

fn page_size() -> u64 {
    let v = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
    if v > 0 {
        v as u64
    } else {
        4096
    }
}

fn scan_procfs(proc_root: &Path) -> HashMap<u32, ProcStat> {
    let mut map = HashMap::new();
    let Ok(entries) = fs::read_dir(proc_root) else {
        return map;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name_str) = name.to_str() else {
            continue;
        };
        let Ok(pid) = name_str.parse::<u32>() else {
            continue;
        };
        let stat_path = entry.path().join("stat");
        let Ok(content) = fs::read_to_string(stat_path) else {
            continue;
        };
        if let Some(stat) = parse_proc_stat(pid, &content) {
            map.insert(pid, stat);
        }
    }
    map
}

/// Collects processes belonging to `root_pid`: its descendant tree (`ppid`)
/// unioned with members of its process group (`pgrp == root_pid`).
///
/// Includes zombies so callers can retain their CPU baseline until reaped,
/// while excluding zombies from live `processCount` and RSS totals.
pub(crate) fn collect_tree(procs: &HashMap<u32, ProcStat>, root_pid: u32) -> Vec<&ProcStat> {
    let mut children: HashMap<u32, Vec<u32>> = HashMap::new();
    for stat in procs.values() {
        children.entry(stat.ppid).or_default().push(stat.pid);
    }

    let mut visited = HashSet::new();
    let mut queue = VecDeque::new();
    if procs.contains_key(&root_pid) {
        visited.insert(root_pid);
        queue.push_back(root_pid);
    }
    for stat in procs.values() {
        if stat.pgrp == root_pid && visited.insert(stat.pid) {
            queue.push_back(stat.pid);
        }
    }

    let mut result = Vec::new();
    while let Some(pid) = queue.pop_front() {
        if let Some(stat) = procs.get(&pid) {
            result.push(stat);
            if let Some(kids) = children.get(&pid) {
                for &kid in kids {
                    if visited.insert(kid) {
                        queue.push_back(kid);
                    }
                }
            }
        }
    }
    result
}

pub(crate) fn compute_from_snapshot(
    app_id: &str,
    runtime: &str,
    root_pid: u32,
    procs: &HashMap<u32, ProcStat>,
    prev_baseline: Option<ProcBaseline>,
    env: SampleEnv,
) -> (AppMetrics, Option<ProcBaseline>) {
    let Some(root) = procs.get(&root_pid) else {
        return (
            AppMetrics::unavailable(
                app_id,
                true,
                runtime,
                MetricsSource::Procfs,
                Some(0),
                "process_not_found",
            ),
            None,
        );
    };
    if root.is_zombie() {
        return (
            AppMetrics::unavailable(
                app_id,
                true,
                runtime,
                MetricsSource::Procfs,
                Some(0),
                "process_not_found",
            ),
            None,
        );
    }

    if let Some(prev) = &prev_baseline {
        if prev.root_pid == root_pid && prev.root_starttime != root.starttime {
            return (
                AppMetrics::unavailable(
                    app_id,
                    true,
                    runtime,
                    MetricsSource::Procfs,
                    Some(0),
                    "pid_reused",
                ),
                None,
            );
        }
    }

    let members = collect_tree(procs, root_pid);
    let mut process_count = 0u32;
    let mut memory_bytes = 0u64;
    for stat in &members {
        if !stat.is_zombie() {
            process_count = process_count.saturating_add(1);
            memory_bytes =
                memory_bytes.saturating_add(stat.rss_pages.saturating_mul(env.page_bytes));
        }
    }

    let mut next_ticks = HashMap::with_capacity(members.len());
    for stat in &members {
        next_ticks.insert(
            (stat.pid, stat.starttime),
            (stat.self_ticks(), stat.reaped_child_ticks()),
        );
    }

    let (cpu_percent, reason) = match &prev_baseline {
        Some(prev) if prev.root_pid == root_pid && prev.root_starttime == root.starttime => {
            match prev.sampled_at {
                Some(prev_at) => {
                    let elapsed = env.now.saturating_duration_since(prev_at).as_secs_f64();
                    if elapsed > 0.0 && env.ticks_per_sec > 0 {
                        let mut delta_self = 0u64;
                        let mut delta_reaped = 0u64;
                        for stat in &members {
                            let key = (stat.pid, stat.starttime);
                            let curr_self = stat.self_ticks();
                            let curr_reaped = stat.reaped_child_ticks();
                            if let Some(&(old_self, old_reaped)) = prev.cpu_ticks.get(&key) {
                                delta_self =
                                    delta_self.saturating_add(curr_self.saturating_sub(old_self));
                                delta_reaped = delta_reaped
                                    .saturating_add(curr_reaped.saturating_sub(old_reaped));
                            } else if stat.starttime >= root.starttime {
                                delta_self = delta_self.saturating_add(curr_self);
                                delta_reaped = delta_reaped.saturating_add(curr_reaped);
                            }
                        }
                        // Subtract previous (self + reaped) ticks of processes that vanished since
                        // the last sample so their full reaped cutime/cstime contribution isn't
                        // double-counted when reaped by their parent.
                        let vanished_total = prev
                            .cpu_ticks
                            .iter()
                            .filter(|(k, _)| !next_ticks.contains_key(*k))
                            .fold(0u64, |acc, (_, &(old_self, old_reaped))| {
                                acc.saturating_add(old_self.saturating_add(old_reaped))
                            });
                        let delta_exited = delta_reaped.saturating_sub(vanished_total);
                        let delta_ticks = delta_self.saturating_add(delta_exited);
                        let cpu_secs = (delta_ticks as f64) / (env.ticks_per_sec as f64);
                        let pct = round_one_decimal((cpu_secs / elapsed) * 100.0);
                        (Some(pct), None)
                    } else {
                        (None, Some("warming_up".to_owned()))
                    }
                }
                None => (None, Some("warming_up".to_owned())),
            }
        }
        _ => (None, Some("warming_up".to_owned())),
    };

    let next_baseline = ProcBaseline {
        root_pid,
        root_starttime: root.starttime,
        sampled_at: Some(env.now),
        cpu_ticks: next_ticks,
    };

    let metrics = AppMetrics {
        id: app_id.to_owned(),
        running: true,
        runtime: runtime.to_owned(),
        available: true,
        source: MetricsSource::Procfs,
        sampled_at_ms: Some(env.sampled_at_ms),
        interval_ms: default_interval_ms(),
        cpu_percent,
        memory_bytes: Some(memory_bytes),
        process_count: Some(process_count),
        reason,
    };

    (metrics, Some(next_baseline))
}

pub(crate) fn sample_process_tree(
    app_id: &str,
    runtime: &str,
    root_pid: u32,
    prev_baseline: Option<ProcBaseline>,
) -> (AppMetrics, Option<ProcBaseline>) {
    let procs = scan_procfs(Path::new("/proc"));
    let env = SampleEnv {
        now: Instant::now(),
        sampled_at_ms: now_ms(),
        ticks_per_sec: clk_tck(),
        page_bytes: page_size(),
    };
    compute_from_snapshot(app_id, runtime, root_pid, &procs, prev_baseline, env)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn sample_env(now: Instant, sampled_at_ms: u64) -> SampleEnv {
        SampleEnv {
            now,
            sampled_at_ms,
            ticks_per_sec: 100,
            page_bytes: 4096,
        }
    }

    fn stat(
        pid: u32,
        ppid: u32,
        pgrp: u32,
        utime: u64,
        starttime: u64,
        rss_pages: u64,
    ) -> ProcStat {
        ProcStat {
            pid,
            state: 'S',
            ppid,
            pgrp,
            utime,
            stime: 0,
            cutime: 0,
            cstime: 0,
            starttime,
            rss_pages,
        }
    }

    #[test]
    fn parses_proc_stat_with_spaces_and_parentheses_in_comm() {
        let line = "4242 (my (weird) proc) S 100 4242 4242 0 -1 4194304 10 0 0 0 150 50 12 8 20 0 4 0 987654 12345678 512 18446744073709551615 0 0 0 0 0 0 0 0 0 0 0 0 17 1 0 0 0 0 0";
        let s = parse_proc_stat(4242, line).expect("valid /proc/pid/stat");
        assert_eq!(s.pid, 4242);
        assert_eq!(s.state, 'S');
        assert_eq!(s.ppid, 100);
        assert_eq!(s.pgrp, 4242);
        assert_eq!(s.utime, 150);
        assert_eq!(s.stime, 50);
        assert_eq!(s.cutime, 12);
        assert_eq!(s.cstime, 8);
        assert_eq!(s.starttime, 987654);
        assert_eq!(s.rss_pages, 512);
    }

    #[test]
    fn first_sample_warms_up_then_computes_cpu_and_handles_child_exit() {
        let t0 = Instant::now();
        let mut procs = HashMap::new();
        let mut root = stat(100, 1, 100, 10, 500, 100);
        root.stime = 5;
        let mut child = stat(101, 100, 100, 20, 510, 200);
        child.state = 'R';
        let mut zombie = stat(102, 100, 100, 5, 515, 50);
        zombie.state = 'Z';
        procs.insert(100, root);
        procs.insert(101, child);
        procs.insert(102, zombie);
        procs.insert(999, stat(999, 1, 999, 500, 10, 999));

        let (m1, b1) =
            compute_from_snapshot("demo", "process", 100, &procs, None, sample_env(t0, 1000));
        assert!(m1.available);
        assert_eq!(m1.cpu_percent, None);
        assert_eq!(m1.reason.as_deref(), Some("warming_up"));
        assert_eq!(m1.process_count, Some(2));
        assert_eq!(m1.memory_bytes, Some(300 * 4096));

        // 1 second later: root adds 25 ticks; child 101 ran 10 more ticks (total 30) and was reaped;
        // zombie 102 (5 ticks) was also reaped into root's cutime (total cutime = 35).
        let mut procs2 = HashMap::new();
        let mut root2 = stat(100, 1, 100, 30, 500, 150);
        root2.stime = 10;
        root2.cutime = 35;
        procs2.insert(100, root2);

        let (m2, _b2) = compute_from_snapshot(
            "demo",
            "process",
            100,
            &procs2,
            b1,
            sample_env(t0 + Duration::from_secs(1), 2000),
        );
        assert!(m2.available);
        assert_eq!(m2.reason, None);
        // 25 (root) + (35 - 20 - 5) (child 101 delta after t0; zombie 102's 5 ticks already in baseline) = 35%
        assert_eq!(m2.cpu_percent, Some(35.0));
        assert_eq!(m2.process_count, Some(1));
        assert_eq!(m2.memory_bytes, Some(150 * 4096));
    }

    #[test]
    fn does_not_double_count_reaped_grandchildren_or_delayed_zombie_reaping() {
        let t0 = Instant::now();
        // At t0: root (100) has child (101) which already reaped a grandchild (cutime=50) before t0.
        let mut procs0 = HashMap::new();
        procs0.insert(100, stat(100, 1, 100, 10, 500, 100));
        let mut child0 = stat(101, 100, 100, 20, 510, 200);
        child0.cutime = 50;
        procs0.insert(101, child0);
        let (_m0, b0) =
            compute_from_snapshot("demo", "process", 100, &procs0, None, sample_env(t0, 1000));

        // At t1: child 101 ran 5 more ticks and became a zombie (not yet reaped by root).
        let mut procs1 = HashMap::new();
        procs1.insert(100, stat(100, 1, 100, 15, 500, 100));
        let mut child1 = stat(101, 100, 100, 25, 510, 0);
        child1.state = 'Z';
        child1.cutime = 50;
        procs1.insert(101, child1);
        let (m1, b1) = compute_from_snapshot(
            "demo",
            "process",
            100,
            &procs1,
            b0,
            sample_env(t0 + Duration::from_secs(1), 2000),
        );
        // Zombie is excluded from processCount and RSS, but its 5 final ticks are counted.
        assert_eq!(m1.process_count, Some(1));
        assert_eq!(m1.memory_bytes, Some(100 * 4096));
        assert_eq!(m1.cpu_percent, Some(10.0)); // 5 (root) + 5 (child before exit)

        // At t2: root reaps zombie 101, so root.cutime jumps by 25 (child self) + 50 (grandchild) = 75.
        let mut procs2 = HashMap::new();
        let mut root2 = stat(100, 1, 100, 20, 500, 100);
        root2.cutime = 75;
        procs2.insert(100, root2);
        let (m2, _b2) = compute_from_snapshot(
            "demo",
            "process",
            100,
            &procs2,
            b1,
            sample_env(t0 + Duration::from_secs(2), 3000),
        );
        // Only root's 5 new ticks are counted — neither child's 25 nor grandchild's 50 are double-counted!
        assert_eq!(m2.cpu_percent, Some(5.0));
    }

    #[test]
    fn counts_short_lived_child_cpu_via_reaped_ticks() {
        let t0 = Instant::now();
        let mut procs1 = HashMap::new();
        procs1.insert(100, stat(100, 1, 100, 10, 500, 100));
        let (_m1, b1) =
            compute_from_snapshot("demo", "process", 100, &procs1, None, sample_env(t0, 1000));

        // Between t0 and t1, a short-lived child spawned, used 40 ticks, and exited.
        let mut procs2 = HashMap::new();
        let mut root2 = stat(100, 1, 100, 15, 500, 100);
        root2.cutime = 30;
        root2.cstime = 10;
        procs2.insert(100, root2);

        let (m2, _b2) = compute_from_snapshot(
            "demo",
            "process",
            100,
            &procs2,
            b1,
            sample_env(t0 + Duration::from_secs(1), 2000),
        );
        // 5 (root) + 40 (reaped short-lived child) = 45%
        assert_eq!(m2.cpu_percent, Some(45.0));
    }

    #[test]
    fn detects_root_pid_reuse_via_starttime() {
        let t0 = Instant::now();
        let mut procs = HashMap::new();
        procs.insert(100, stat(100, 1, 100, 10, 500, 100));
        let (_m1, b1) =
            compute_from_snapshot("demo", "process", 100, &procs, None, sample_env(t0, 1000));

        let mut reused = HashMap::new();
        reused.insert(100, stat(100, 1, 100, 1, 9999, 50));
        let (m2, b2) = compute_from_snapshot(
            "demo",
            "process",
            100,
            &reused,
            b1,
            sample_env(t0 + Duration::from_secs(1), 2000),
        );
        assert!(!m2.available);
        assert_eq!(m2.reason.as_deref(), Some("pid_reused"));
        assert!(b2.is_none());
    }
}
