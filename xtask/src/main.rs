mod bundle;
mod package;
mod prepare;
mod trace;
mod translate;
use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{fs, path::Path, process::Command};

#[derive(Deserialize)]
struct Evidence {
    commit: String,
    platform: String,
    environment: String,
    release: bool,
    gpu_path: bool,
    presentation: String,
    trace_sha256: String,
    checks: std::collections::BTreeSet<String>,
    cold_ms: Vec<f64>,
    warm_ms: Vec<f64>,
    toolbar_ms: Vec<f64>,
    escape_ms: Vec<f64>,
    drag: Vec<Vec<Frame>>,
    idle_4k: Vec<Idle>,
    idle_5k: Vec<Idle>,
}
#[derive(Deserialize)]
struct Frame {
    content_id: u64,
    presented_ms: f64,
    cpu_ms: f64,
    gpu_ms: f64,
    compositor_ms: f64,
    queue_depth: u32,
}
#[derive(Deserialize)]
struct Idle {
    rss_bytes: u64,
    bitmaps: u32,
    textures: u32,
    temporary_windows: u32,
    ocr_children: u32,
}
fn quantile(sorted: &[f64], percent: usize) -> f64 {
    sorted[(sorted.len() * percent).div_ceil(100) - 1]
}
fn stats(name: &str, raw: &[f64], required: usize, limit: f64) -> Result<()> {
    ensure!(
        raw.len() >= required && raw.iter().all(|v| v.is_finite() && *v > 0.),
        "{name} missing or invalid samples"
    );
    let mut s = raw.to_vec();
    s.sort_by(f64::total_cmp);
    println!(
        "{name} n={} p50={:.3} p95={:.3} p99={:.3} max={:.3} ms",
        s.len(),
        quantile(&s, 50),
        quantile(&s, 95),
        quantile(&s, 99),
        s.last().unwrap()
    );
    ensure!(quantile(&s, 95) <= limit, "{name} P95 exceeds {limit} ms");
    Ok(())
}
fn frames(run: &[Frame]) -> Result<()> {
    ensure!(run.len() >= 2, "empty run");
    for f in run {
        ensure!(
            [f.cpu_ms, f.gpu_ms, f.compositor_ms, f.presented_ms]
                .iter()
                .all(|n| n.is_finite() && *n >= 0.),
            "bad frame timing"
        );
    }
    let mut gaps = Vec::new();
    for pair in run.windows(2) {
        ensure!(
            pair[1].content_id > pair[0].content_id,
            "repeated or stale content"
        );
        gaps.push(pair[1].presented_ms - pair[0].presented_ms);
    }
    let total = run.last().unwrap().presented_ms - run[0].presented_ms;
    ensure!(total >= 30000., "run shorter than 30s");
    let fps = gaps.len() as f64 * 1000. / total;
    println!(
        "{fps:.3} FPS, peak queue {}",
        run.iter().map(|f| f.queue_depth).max().unwrap()
    );
    stats("frame", &gaps, 1, 10.)?;
    ensure!(
        fps >= 115. && gaps.iter().filter(|x| **x > 33.).count() * 200 < gaps.len(),
        "frame budget failed"
    );
    Ok(())
}
fn memory(samples: &[Idle]) -> Result<()> {
    ensure!(samples.len() == 100, "need exactly 100 idle samples");
    ensure!(
        samples.iter().all(|x| x.rss_bytes > 0
            && x.bitmaps == 0
            && x.textures == 0
            && x.temporary_windows == 0
            && x.ocr_children == 0),
        "resident session resources"
    );
    let twice_median = |s: &[Idle]| {
        let mut values = s
            .iter()
            .map(|v| i128::from(v.rss_bytes))
            .collect::<Vec<_>>();
        values.sort_unstable();
        values[9] + values[10]
    };
    let delta = twice_median(&samples[80..]) - twice_median(&samples[..20]);
    println!("idle RSS delta {:.3} MiB", delta as f64 / 2097152.);
    ensure!(delta <= 2 * 32 * 1024 * 1024, "idle RSS growth >32 MiB");
    Ok(())
}
fn verify(folder: &Path, platform: &str, commit: &str) -> Result<()> {
    let file = folder.join(format!("{platform}.json"));
    let row: Evidence =
        serde_json::from_slice(&fs::read(&file).with_context(|| file.display().to_string())?)?;
    ensure!(
        row.platform == platform && row.commit == commit && row.release && row.gpu_path,
        "wrong platform, candidate or renderer"
    );
    ensure!(
        !row.environment.trim().is_empty()
            && matches!(row.presentation.as_str(), "native" | "high-speed-video"),
        "missing environment or presentation proof"
    );
    let trace = folder.join(format!("{platform}.trace"));
    let mut sha = Sha256::new();
    ensure!(
        std::io::copy(&mut fs::File::open(trace)?, &mut sha)? > 0
            && format!("{:x}", sha.finalize()) == row.trace_sha256,
        "trace missing or corrupted"
    );
    let extra: &[&str] = match platform {
        "windows" => &["100%", "125%", "150%", "200%", "negative-origin-cross-dpi"],
        "macos" => &["retina", "signed", "permissions", "external", "fullscreen"],
        _ => &["ubuntu-24.04-x64", "gnome"],
    };
    for check in [
        "A-F",
        "4k120",
        "1000hz",
        "no-stale-frame",
        "no-hang",
        "coordinates",
        "no-failures",
        "memory-stress",
    ]
    .iter()
    .chain(extra)
    {
        ensure!(row.checks.contains(*check), "missing {check}");
    }
    stats("cold", &row.cold_ms, 20, 500.)?;
    stats("warm", &row.warm_ms, 100, 100.)?;
    stats("toolbar", &row.toolbar_ms, 100, 33.)?;
    stats("escape", &row.escape_ms, 100, 50.)?;
    ensure!(row.drag.len() >= 3, "need 3 drag runs");
    for run in row.drag {
        frames(&run)?;
    }
    memory(&row.idle_4k)?;
    memory(&row.idle_5k)
}
fn main() -> Result<()> {
    std::env::set_current_dir(Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap())?;
    let mut args = std::env::args().skip(1);
    match args.next().as_deref() {
        Some("prepare") => {
            let target = args.next().context("prepare TARGET [--offline]")?;
            prepare::run(&target, args.any(|a| a == "--offline"))?;
        }
        Some("translate") => {
            let target = args.next().context("translate TARGET [--offline]")?;
            translate::run(&target, args.any(|a| a == "--offline"))?;
        }
        Some("test") => {
            ensure!(
                Command::new("cargo")
                    .args(["test", "--workspace", "--locked", "--release"])
                    .status()?
                    .success(),
                "tests failed"
            );
        }
        Some("trace") => trace::report(&args.next().context("trace FILE_PREFIX")?)?,
        Some("package") => package::package(args.any(|s| s == "--offline"))?,
        Some("mac-bundle") => {
            bundle::build(false)?;
        }
        Some("mac-probe") => {
            bundle::build(true)?;
        }
        Some("gate" | "release-gate") => {
            let release = std::env::args().nth(1).as_deref() == Some("release-gate");
            let folder = args.next().unwrap_or_else(|| "target/evidence".into());
            let revision = Command::new("git").args(["rev-parse", "HEAD"]).output()?;
            ensure!(revision.status.success(), "no git candidate");
            let mut blocked = false;
            let targets: &[&str] = if release {
                &["macos", "windows", "linux-wayland", "linux-x11"]
            } else {
                &["macos"]
            };
            for &platform in targets {
                if let Err(e) = verify(
                    Path::new(&folder),
                    platform,
                    std::str::from_utf8(&revision.stdout)?.trim(),
                ) {
                    eprintln!("{platform} BLOCKED {e:#}");
                    blocked = true;
                }
            }
            if blocked && release {
                bail!("Cross-platform release blocked");
            }
            ensure!(
                !blocked,
                "macOS evidence incomplete or outside original thresholds. Development authorized separately."
            );
            ensure!(
                Command::new("git")
                    .args(["status", "--porcelain"])
                    .output()?
                    .stdout
                    .is_empty(),
                "dirty candidate"
            );
            println!("Numerical checks complete. Inspect the presentation traces before sign-off.");
        }
        _ => bail!(
            "cargo xtask prepare TARGET [--offline] | translate TARGET [--offline] | test | package [--offline] | mac-bundle | gate [directory] | release-gate [directory]"
        ),
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn percentile_boundary() {
        let mut times = vec![100.; 100];
        times[95..].fill(101.);
        assert!(stats("warm", &times, 100, 100.).is_ok());
        times[94] = 101.;
        assert!(stats("warm", &times, 100, 100.).is_err());
        assert!(stats("warm", &times[..99], 100, 100.).is_err());
    }
    #[test]
    fn resource_boundary() {
        let mut s = (0..100)
            .map(|i| Idle {
                rss_bytes: 1 + if i >= 80 { 32 << 20 } else { 0 },
                bitmaps: 0,
                textures: 0,
                temporary_windows: 0,
                ocr_children: 0,
            })
            .collect::<Vec<_>>();
        assert!(memory(&s).is_ok());
        s[50].textures = 1;
        assert!(memory(&s).is_err());
        s[50].textures = 0;
        for v in &mut s[80..] {
            v.rss_bytes += 1;
        }
        assert!(memory(&s).is_err());
    }
    #[test]
    fn repeated_content_cannot_pass() {
        let mut f = (0..=3600)
            .map(|i| Frame {
                content_id: i,
                presented_ms: i as f64 * 1000. / 120.,
                cpu_ms: 1.,
                gpu_ms: 1.,
                compositor_ms: 1.,
                queue_depth: 1,
            })
            .collect::<Vec<_>>();
        assert!(frames(&f).is_ok());
        f[10].content_id = 9;
        assert!(frames(&f).is_err());
    }
}

#[test]
fn mac_audit_matches_command_baseline_and_source_anchors() {
    let commands: Vec<_> = include_str!("../../tests/baseline.tsv")
        .lines()
        .filter_map(|line| line.strip_prefix("command\t"))
        .collect();
    let rows: Vec<_> = include_str!("../../docs/mac-command-audit.md")
        .lines()
        .filter(|line| line.starts_with('|') && line.as_bytes()[1].is_ascii_digit())
        .collect();
    assert_eq!(commands.len(), 135);
    assert_eq!(commands.len(), rows.len());
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    for (i, (command, row)) in commands.into_iter().zip(rows).enumerate() {
        let n = i + 1;
        let col: Vec<_> = row.split('|').collect();
        assert_eq!(col.len(), 8, "{row}");
        assert_eq!(col[1], n.to_string());
        assert_eq!(
            command,
            format!("{}\t{}", col[2].trim_matches('`'), col[3].trim_matches('`'))
        );
        match n {
            40 | 110..=112 => assert_eq!(col[4], "仅 Linux"),
            129 | 130 => assert_eq!(col[4], "禁用"),
            _ => {
                assert!(matches!(col[4], "架构替代" | "原生实现"));
                let (file, anchor) = col[5].split_once(") ").unwrap();
                let file = file.split_once("](../").unwrap().1;
                let code = fs::read_to_string(root.join(file)).unwrap();
                assert!(code.contains(anchor.trim_matches('`')), "{row}");
            }
        }
    }
}
