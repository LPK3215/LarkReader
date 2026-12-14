//! 从测试库读取音视频原件。该测试不修改飞书文档，要求已登录的用户可以下载测试附件。
//! 先设置 LR_TEST_URL 为「文件附件文档」的知识库链接，再在仓库根目录执行
//! cargo test --manifest-path src-tauri/Cargo.toml --test media_live -- --ignored --nocapture --test-threads=1
use lark_reader_lib::{lark, models::Settings, wiki};
use pulldown_cmark::{Event, Parser, Tag};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use std::{fs, path::Path};

const VIDEOS: &str = include_str!("../../docs/e2e-fixtures/video-live.json");
const AUDIO: &str = include_str!("../../docs/e2e-fixtures/audio-live.json");

fn test_url() -> String {
    std::env::var("LR_TEST_URL").expect("请将 LR_TEST_URL 设为测试库中文件附件文档的链接")
}

#[derive(Deserialize)]
struct Sample {
    name: String,
    size: u64,
    sha256: String,
}

fn has_staged_mp4(dir: &Path) -> bool {
    fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .any(|entry| {
            let path = entry.path();
            if path.is_dir() {
                has_staged_mp4(&path)
            } else {
                path.extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("mp4"))
            }
        })
}

#[tokio::test]
#[ignore = "需要真实飞书用户登录和测试库访问权限"]
async fn cancel_after_first_video() {
    fs::create_dir_all(lark_reader_lib::logger::log_dir()).unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let cancelled = Arc::new(AtomicBool::new(false));
    let settings = Settings::default();
    let url = test_url();
    let export = wiki::extract_wiki_controlled(
        &url,
        tmp.path().to_str().unwrap(),
        &settings,
        None,
        None,
        Some(cancelled.clone()),
    );
    tokio::pin!(export);
    let result = loop {
        tokio::select! {
            result = &mut export => break result.unwrap(),
            _ = tokio::time::sleep(std::time::Duration::from_millis(50)) => {
                if has_staged_mp4(tmp.path()) {
                    cancelled.store(true, Ordering::Relaxed);
                    break export.await.unwrap();
                }
            }
        }
    };
    assert!(cancelled.load(Ordering::Relaxed) && result.cancelled);
    assert_eq!(
        result.success_count + result.partial_count + result.failed_count,
        0
    );
    assert!(result.results.is_empty());
    assert_eq!(fs::read_dir(result.output_root).unwrap().count(), 0);
    println!("检测到首个 MP4 落盘后取消，导出目录无残留");
}

#[tokio::test]
#[ignore = "需要真实飞书用户登录和测试库访问权限"]
async fn download_media_from_attachment_doc() {
    std::fs::create_dir_all(lark_reader_lib::logger::log_dir()).expect("创建导出日志目录");
    let (identity, status, _) = lark::whoami().expect("读取登录状态");
    assert_eq!(identity, "user");
    assert!(
        matches!(status.as_str(), "ready" | "needs_refresh"),
        "请先登录飞书，当前状态 {status}"
    );
    let scopes = lark::check_scopes();
    assert_ne!(scopes.state, "missing", "{}", scopes.message);
    for (run, video, audio) in [
        ("both", true, true),
        ("audio-only", false, true),
        ("video-only", true, false),
        ("off", false, false),
    ] {
        check_export(
            run,
            Settings {
                download_images: video && audio,
                download_videos: video,
                download_audio: audio,
                ..Settings::default()
            },
        )
        .await;
    }
}

async fn check_export(run: &str, settings: Settings) {
    let output = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("target/media-live-check")
        .join(run);
    let result = wiki::extract_wiki(&test_url(), output.to_str().unwrap(), &settings, None)
        .await
        .expect("扫描并导出飞书测试文档");
    println!("导出目录 {}", result.output_root);
    assert!(!result.cancelled);
    assert_eq!(result.failed_count, 0, "{:?}", result.failures);
    assert_eq!(result.partial_count, 0, "测试文档只完成部分导出");
    assert!(result.success_count >= 1);
    let doc = result
        .results
        .iter()
        .find(|doc| doc.title.ends_with("文件附件文档"))
        .expect("缺少目标文档");
    let md = fs::read_to_string(&doc.filepath).unwrap();
    let doc_path = Path::new(&doc.filepath);
    for name in ["test_attachment.pdf", "员工数据.csv", "LR-TypeScript.ts"] {
        assert!(
            md.contains(&format!("name=\"{name}\"")),
            "其他附件被改写 {name}"
        );
    }
    for path in doc.video_paths.iter().chain(&doc.audio_paths) {
        assert!(result.items.iter().any(|item| item.paths.contains(path)));
    }
    check_files(
        doc_path,
        &md,
        &doc.video_paths,
        VIDEOS,
        "videos",
        "视频",
        settings.download_videos,
    );
    check_files(
        doc_path,
        &md,
        &doc.audio_paths,
        AUDIO,
        "audio",
        "音频",
        settings.download_audio,
    );
    println!(
        "{run} 核验通过，视频 {} 个，音频 {} 个",
        doc.video_paths.len(),
        doc.audio_paths.len()
    );
}

fn check_files(
    doc_path: &Path,
    md: &str,
    paths: &[String],
    manifest: &str,
    suffix: &str,
    kind: &str,
    enabled: bool,
) {
    let folder = format!(
        "{}_{suffix}",
        doc_path.file_stem().unwrap().to_string_lossy()
    );
    let dir = doc_path.with_file_name(&folder);
    let mut samples: Vec<Sample> = serde_json::from_str(manifest).unwrap();
    assert!(!samples.is_empty());
    if !enabled {
        assert!(paths.is_empty() && !dir.exists());
        assert!(!md.contains(&format!("{folder}/")) && md.contains(&format!("已关闭{kind}下载")));
        let plain = md.replace('\\', "");
        assert!(samples.iter().all(|s| plain.contains(&s.name)));
        return;
    }
    let base = reqwest::Url::from_file_path(doc_path).unwrap();
    let links: Vec<_> = Parser::new(md)
        .filter_map(|e| match e {
            Event::Start(Tag::Link { dest_url, .. })
                if dest_url.starts_with(&format!("{folder}/")) =>
            {
                Some(base.join(&dest_url).unwrap().to_file_path().unwrap())
            }
            _ => None,
        })
        .collect();
    for media in paths {
        let path = Path::new(media);
        assert_eq!(path.parent(), Some(dir.as_path()));
        let name = path
            .file_name()
            .unwrap()
            .to_str()
            .unwrap()
            .split_once('_')
            .unwrap()
            .1;
        let mut hash = Sha256::new();
        let size = std::io::copy(&mut fs::File::open(path).unwrap(), &mut hash).unwrap();
        let sha256 = format!("{:x}", hash.finalize());
        let i = samples
            .iter()
            .position(|s| s.name == name && s.size == size && s.sha256 == sha256)
            .unwrap_or_else(|| panic!("{kind}重复、原名或内容不符 {name} ({size} 字节)"));
        samples.swap_remove(i);
        assert!(
            links.iter().any(|link| link == path),
            "缺少可用的本地链接 {name}"
        );
    }
    assert!(
        samples.is_empty(),
        "漏下载{kind} {:?}",
        samples.iter().map(|s| &s.name).collect::<Vec<_>>()
    );
    assert_eq!(links.len(), paths.len());
    assert_eq!(fs::read_dir(&dir).unwrap().count(), paths.len());
}
