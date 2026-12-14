//! 只读测试。四个环境变量依次指向文件直链、文件节点、文档直链、位置测试页。
use lark_reader_lib::{
    models::{Settings, WikiNodeType},
    wiki,
};
use sha2::{Digest, Sha256};
use std::{fs, path::Path};

fn check(path: &Path, sample: &serde_json::Value) {
    let bytes = fs::read(path).unwrap();
    assert_eq!(bytes.len() as u64, sample["size"], "文件大小不符 {path:?}");
    assert_eq!(
        format!("{:x}", Sha256::digest(bytes)),
        sample["sha256"],
        "原件不符 {path:?}"
    );
}

#[tokio::test]
#[ignore = "需要飞书测试库读取权限"]
async fn export_locations() {
    fs::create_dir_all(lark_reader_lib::logger::log_dir()).unwrap();
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/media-locations");
    let videos: serde_json::Value =
        serde_json::from_str(include_str!("../../docs/e2e-fixtures/video-live.json")).unwrap();
    let audio: serde_json::Value =
        serde_json::from_str(include_str!("../../docs/e2e-fixtures/audio-live.json")).unwrap();
    for (mode, key) in [
        ("direct", "LR_FILE_URL"),
        ("node", "LR_NODE_URL"),
        ("tree", "LR_PLACES_URL"),
        ("doc", "LR_DOC_URL"),
    ] {
        let url = std::env::var(key).unwrap();
        let out = wiki::extract_wiki(
            &url,
            root.join(mode).to_str().unwrap(),
            &Settings::default(),
            None,
        )
        .await
        .expect("读取真实飞书链接");
        println!(
            "{mode} 目录 {} 成功 {} 部分 {} 失败 {}",
            out.output_root, out.success_count, out.partial_count, out.failed_count
        );
        assert!(!out.cancelled);
        assert_eq!(out.failed_count + out.partial_count + out.skipped_count, 0);
        if mode == "direct" || mode == "node" {
            assert_eq!(out.items.len(), 1);
            assert_eq!(out.items[0].paths.len(), 1);
            check(Path::new(&out.items[0].paths[0]), &videos[0]);
            continue;
        }
        assert_eq!(out.results.len(), 1);
        let doc = &out.results[0];
        let md = fs::read_to_string(&doc.filepath).unwrap();
        let expected_video = [
            ("表格.竖屏.MOV", 1),
            ("提示块.webm", 2),
            ("分栏.mkv", 3),
            ("引用.mp4", 13),
            ("片段.版本2.AVI", 4),
            ("无后缀视频.mp4", 0),
            ("伪后缀数据.mp4", 12),
            ("独立视频 [测试] #01.MP4", 0),
            ("实际为视频.mp4", 0),
            ("独立视频无后缀.webm", 2),
        ];
        let expected_audio = [
            ("表格.配音.Mp3", 1),
            ("分栏.flac", 4),
            ("列表.opus", 7),
            ("片段.人声.M4A", 3),
            ("无后缀音频.wav", 0),
            ("独立录音.m4a", 3),
            ("实际为录音.wav", 0),
            ("纯音频文件.flac", 4),
        ];
        for (paths, samples, expected) in [
            (&doc.video_paths, &videos, expected_video.as_slice()),
            (&doc.audio_paths, &audio, expected_audio.as_slice()),
        ] {
            assert_eq!(paths.len(), expected.len());
            for &(name, index) in expected {
                let path = paths
                    .iter()
                    .find(|p| p.ends_with(&format!("_{name}")))
                    .unwrap_or_else(|| panic!("缺少 {name}"));
                check(Path::new(path), &samples[index]);
            }
        }
        assert_eq!(md.matches("_videos/").count(), 12);
        assert_eq!(md.matches("_audio/").count(), 8);
        for text in [
            "左前",
            "左后",
            "右前",
            "右后",
            "提示开始",
            "提示结束",
            "左栏",
            "右栏",
            "引用前",
            "引用后",
            "项目一",
            "开始甲",
            "中间乙",
            "结束丙",
            "点击观看",
            "普通二进制.bin",
        ] {
            assert!(md.contains(text), "正文丢失 {text}");
        }
        println!("{mode} 嵌入文件 18 个，引用 20 处，文件名及 SHA-256 一致");
        if mode == "doc" {
            assert_eq!(out.items.len(), 1);
            continue;
        }
        let files: Vec<_> = out
            .items
            .iter()
            .filter(|it| matches!(it.obj_type, WikiNodeType::File))
            .flat_map(|it| it.paths.iter())
            .collect();
        assert_eq!(files.len(), 3);
        for (name, sample) in [
            ("独立视频 [测试] #01.MP4", &videos[0]),
            ("独立录音.m4a", &audio[3]),
            ("独立视频无后缀.webm", &videos[2]),
        ] {
            check(
                Path::new(files.iter().find(|p| p.ends_with(name)).unwrap()),
                sample,
            );
        }
        let table = out
            .items
            .iter()
            .find(|it| matches!(it.obj_type, WikiNodeType::Bitable))
            .unwrap();
        assert_eq!(table.paths.len(), 3);
        for (name, sample) in [("表格.竖屏.MOV", &videos[1]), ("表格.配音.Mp3", &audio[1])]
        {
            let path = table.paths.iter().find(|p| p.ends_with(name)).unwrap();
            assert!(path.contains("行0001"));
            check(Path::new(path), sample);
        }
        println!("3 个独立媒体、2 个多维表格附件核对一致");
    }
}
