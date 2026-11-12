//! Extraction against the real 7-Zip (skipped when 7-Zip is not installed).
use std::process::Command;

use fgd_core::extractor::{archive_sets, find_tool, Extractor};

#[test]
fn extracts_every_set_reports_progress_and_deletes_archives() {
    let Some(tool) = find_tool(None) else {
        eprintln!("7-Zip not installed, skipping");
        return;
    };
    let dir = std::env::temp_dir().join(format!("fgd_extract_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let src = dir.join("src");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(src.join("setup.exe"), vec![7u8; 3_000_000]).unwrap();
    std::fs::write(src.join("data.bin"), (0..2_000_000u32).map(|i| (i * 31 % 251) as u8).collect::<Vec<_>>()).unwrap();
    let out = dir.join("out");
    std::fs::create_dir_all(&out).unwrap();
    let status = Command::new(&tool).args(["a", "-tzip", "-mx0"]).arg(out.join("Game.zip")).arg(src.join("*")).output().unwrap();
    assert!(status.status.success());
    assert_eq!(archive_sets(&out).len(), 1);

    let ex = Extractor::new(Some(tool));
    let seen = std::sync::Mutex::new(Vec::<f64>::new());
    let progress = |p: f64, _t: &str| seen.lock().unwrap().push(p);
    let result = ex.extract(&out, true, &progress, &|_, _| {});
    assert_eq!(result, Ok("Extracted 1 archive set(s).".to_string()));
    assert!(out.join("setup.exe").is_file() && out.join("data.bin").is_file());
    assert_eq!(std::fs::metadata(out.join("setup.exe")).unwrap().len(), 3_000_000);
    assert!(!out.join("Game.zip").exists(), "archives are deleted after a clean extraction");
    assert!(!seen.lock().unwrap().is_empty(), "progress was reported");
    std::fs::remove_dir_all(&dir).ok();
}
