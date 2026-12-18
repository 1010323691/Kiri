//! Diagnose a signed Metal probe run. Never synthesize hardware gate records.
use super::*;
use std::collections::BTreeMap;

#[derive(Default)]
struct Session {
    times: BTreeMap<String, f64>,
}
fn parse_presentations(raw: &str) -> Result<Vec<(f64, u64)>> {
    let mut rows = Vec::new();
    for line in raw.lines() {
        let fields: Vec<_> = line.split(',').collect();
        ensure!(
            fields.len() == 4 && fields[0] == "present",
            "invalid Metal record"
        );
        let time: f64 = fields[2].parse()?;
        ensure!(time.is_finite() && time >= 0., "bad present time");
        if time > 0. {
            rows.push((time, fields[3].parse()?));
        }
    }
    rows.sort_by(|a, b| a.0.total_cmp(&b.0));
    Ok(rows)
}
fn changed(rows: &[(f64, u64)], start: f64, end: f64) -> Vec<f64> {
    let mut last = 0;
    let mut result = Vec::new();
    for &(time, id) in rows {
        if !(start..end).contains(&time) || id == 0 || id == last || (id >> 62) != 0 {
            continue;
        }
        last = id;
        result.push(time);
    }
    result
}
pub fn report(base: &str) -> Result<()> {
    let frames = parse_presentations(&fs::read_to_string(format!("{base}.csv"))?)?;
    let mut sessions = BTreeMap::<usize, Session>::new();
    let log = fs::read_to_string(format!("{base}.log"))?;
    summarize_load(&log)?;
    ensure!(
        !log.contains("aborted for system load")
            && !log.contains("fallback")
            && !log.contains("timeout"),
        "fallback or timeout"
    );
    for line in log.lines() {
        let mut f = line.split(',');
        let Some(k @ ("start" | "shown" | "release" | "drag" | "hide" | "idle")) = f.next() else {
            continue;
        };
        let i = f.next().context("no session")?.parse()?;
        let value = f.next().context("no timestamp")?.parse()?;
        sessions
            .entry(i)
            .or_default()
            .times
            .insert(k.to_string(), value);
    }
    ensure!(!sessions.is_empty(), "no sessions");
    let mut first = vec![];
    let mut toolbar = vec![];
    let mut idle = vec![];
    let mut show = vec![];
    let mut present = vec![];
    let mut failures = 0;
    for (i, session) in sessions {
        let get = |k: &str| {
            session
                .times
                .get(k)
                .copied()
                .with_context(|| format!("session {i} missing {k}"))
        };
        let (start, drag, release, hide) =
            (get("start")?, get("drag")?, get("release")?, get("hide")?);
        ensure!(
            start < drag && drag < release && release < hide,
            "bad event order"
        );
        let frozen = frames
            .iter()
            .find(|(t, id)| *t >= start && *t < drag && *id == 0);
        let bar = frames
            .iter()
            .find(|(t, id)| *t >= release && *t < hide && *id >> 62 == 1);
        if i > 0 {
            idle.push(get("idle")?);
        }
        if let Some(&(t, _)) = frozen {
            let warm = (t - start) * 1000.;
            print!("session {i} first {warm:.2} ms ");
            if i > 0 {
                let shown = get("shown")?;
                first.push(warm);
                show.push((shown - start) * 1000.);
                present.push((t - shown) * 1000.);
            }
        } else {
            failures += 1;
            print!("session {i} no frozen frame before input ");
        }
        if let Some(&(t, _)) = bar {
            let ms = (t - release) * 1000.;
            println!("toolbar {ms:.2} ms");
            if i > 0 {
                toolbar.push(ms);
            }
        } else {
            failures += 1;
            println!("no toolbar frame");
        }
        if release - drag >= 30. {
            let times = changed(&frames, drag, release);
            ensure!(times.len() > 1, "no changing frames");
            let mut gaps = times
                .windows(2)
                .map(|x| (x[1] - x[0]) * 1000.)
                .collect::<Vec<_>>();
            gaps.sort_by(f64::total_cmp);
            let fps = times.len() as f64 / (release - drag);
            let slow = gaps.iter().filter(|t| **t > 33.).count();
            println!(
                "{} changes {:.3} s {fps:.3} FPS P95 {:.3} ms max {:.3} ms >33 ms {slow}/{}",
                times.len(),
                release - drag,
                quantile(&gaps, 95),
                gaps.last().unwrap(),
                gaps.len()
            );
        }
    }
    if idle.len() >= 100 {
        let median = |s: &[f64]| {
            let mut v = s.to_vec();
            v.sort_by(f64::total_cmp);
            (v[9] + v[10]) / 2.
        };
        println!(
            "RSS delta {:.3} MiB",
            (median(&idle[idle.len() - 20..]) - median(&idle[..20])) / 1048576.
        );
        for (name, raw) in [
            ("trigger to show", show),
            ("show to first presentation", present),
            ("internal trigger", first),
            ("toolbar presentation", toolbar),
        ] {
            if !raw.is_empty() {
                stats(name, &raw, 1, f64::MAX)?;
            }
        }
    }
    println!("Diagnostic only. No physical key or click latency verified.");
    ensure!(failures == 0, "{failures} missing presentations");
    Ok(())
}

#[test]
fn ignores_discarded_drawables_and_repeated_scans() {
    let rows =
        parse_presentations("present,0,0,5\npresent,1,1.0,5\npresent,2,1.1,5\npresent,3,1.2,6")
            .unwrap();
    assert_eq!(changed(&rows, 0., 2.), [1., 1.2]);
}

fn summarize_load(log: &str) -> Result<()> {
    let mut rows = Vec::new();
    for line in log.lines().filter_map(|s| s.strip_prefix("system,")) {
        let row = line
            .split(',')
            .map(str::parse::<f64>)
            .collect::<std::result::Result<Vec<_>, _>>()?;
        ensure!(
            row.len() == 9 && row.iter().all(|v| v.is_finite()),
            "invalid load record"
        );
        rows.push(row);
    }
    if rows.is_empty() {
        return Ok(());
    }
    for (column, name) in [
        (1, "system CPU %"),
        (2, "process CPU % of one core"),
        (3, "system GPU %"),
        (4, "process RSS MiB"),
        (5, "memory pressure"),
        (8, "thermal state"),
    ] {
        let mut values: Vec<_> = rows
            .iter()
            .map(|r| r[column])
            .filter(|v| *v >= 0.)
            .collect();
        if values.is_empty() {
            println!("{name} unavailable");
            continue;
        }
        if column == 4 {
            values.iter_mut().for_each(|v| *v /= 1048576.);
        }
        values.sort_by(f64::total_cmp);
        println!(
            "{name} n={} P50 {:.2} P95 {:.2} max {:.2}",
            values.len(),
            quantile(&values, 50),
            quantile(&values, 95),
            values.last().unwrap()
        );
    }
    let first = &rows[0];
    let last = rows.last().unwrap();
    if rows
        .iter()
        .all(|r| r[6] < u64::MAX as f64 && r[7] < u64::MAX as f64)
    {
        println!(
            "swap used change {:.2} MiB, swapouts {:.0} pages",
            (last[6] - first[6]) / 1048576.,
            last[7] - first[7]
        );
    } else {
        println!("swap statistics unavailable");
    }
    Ok(())
}
