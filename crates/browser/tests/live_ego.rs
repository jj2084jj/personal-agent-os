//! Real ego-browser measurement for `UX-10@1` (needs ego lite running):
//! `cargo test -p pao-browser --test live_ego -- --ignored --nocapture`
use pao_browser::live::{LiveFrame, capture};
use std::path::PathBuf;
use std::time::{Duration, Instant};

const SPACE: &str = "pao live view probe";

fn ego() -> PathBuf {
    PathBuf::from(std::env::var("HOME").unwrap()).join(".local/bin/ego-browser")
}

fn ego_nodes() -> usize {
    let out = std::process::Command::new("pgrep").args(["-f", "ego-browser nodejs -e"]).output().unwrap();
    String::from_utf8_lossy(&out.stdout).lines().count()
}

#[tokio::test]
#[ignore]
async fn live_view_meets_ux10_timings_and_stops_on_drop() {
    let mut b = pao_browser::Browser::new(ego(), SPACE.into());
    b.run(pao_browser::Action::Goto { url: "https://example.com".into() }).await.unwrap();

    let before = ego_nodes();
    let (tx, mut rx) = tokio::sync::mpsc::channel(4);
    let spaces = vec![SPACE.to_string()];
    let t0 = Instant::now();
    let job = tokio::spawn(async move { capture(&ego(), &spaces, tx).await });

    let mut first = None;
    let mut frames = 0;
    while t0.elapsed() < Duration::from_secs(6) {
        match tokio::time::timeout(Duration::from_secs(3), rx.recv()).await {
            Ok(Some(LiveFrame::Frame { jpeg_base64, title, url, .. })) => {
                assert!(!jpeg_base64.is_empty());
                assert_eq!(title, "Example Domain");
                assert_eq!(url, "https://example.com/");
                first.get_or_insert(t0.elapsed());
                frames += 1;
            }
            Ok(Some(LiveFrame::Idle)) => panic!("probe space should be visible"),
            _ => break,
        }
    }
    let first = first.expect("no frame");
    let fps = (frames - 1) as f64 / (t0.elapsed() - first).as_secs_f64();
    println!("first frame {first:?}, {fps:.1} frames/s");
    assert!(first < Duration::from_secs(2), "first frame {first:?}");
    assert!((3.0..=5.5).contains(&fps), "{fps} frames/s");

    job.abort();
    let _ = job.await;
    let t1 = Instant::now();
    while ego_nodes() > before && t1.elapsed() < Duration::from_secs(1) {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(ego_nodes() <= before, "capture process still running 1s after close");

    // The agent can keep working in the same space afterwards.
    b.run(pao_browser::Action::Goto { url: "https://example.org".into() }).await.unwrap();
    b.run(pao_browser::Action::Finish).await.unwrap();
}

#[tokio::test]
#[ignore]
async fn live_view_reports_idle_without_agent_space() {
    let (tx, mut rx) = tokio::sync::mpsc::channel(4);
    let job = tokio::spawn(async move { capture(&ego(), &["pao no-such-space".to_string()], tx).await });
    let got = tokio::time::timeout(Duration::from_secs(3), rx.recv()).await.unwrap();
    assert_eq!(got, Some(LiveFrame::Idle));
    job.abort();
}
