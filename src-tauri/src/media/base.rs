//! 多维表格中的附件由记录、字段和文件 token 定位。保持导出的 NDJSON 不变。
use super::{file_token, generic_name, Attachment, Kind, LocalMedia, Source};
use crate::error::{AppError, AppResult};
use crate::models::{MediaPreviewData, Settings};
use crate::{lark, markdown};
use serde_json::Value;
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

pub(crate) fn export(
    base: &str,
    table: &str,
    records: &Path,
    settings: &Settings,
    cancelled: Option<&AtomicBool>,
) -> AppResult<LocalMedia> {
    let mut result = LocalMedia::default();
    if !settings.download_audio && !settings.download_videos {
        return Ok(result);
    }
    let manifest = records.with_extension("manifest.json");
    // 旧版 CLI 没有 manifest 时只匹配带 file_token 和 name 的数组元素。
    let schema: Option<Value> = if manifest.exists() {
        Some(
            serde_json::from_reader(fs::File::open(manifest)?)
                .map_err(|e| AppError::JsonParse(e.to_string()))?,
        )
    } else {
        None
    };
    let parent = records
        .parent()
        .ok_or_else(|| AppError::InvalidInput("表格缺少输出目录".into()))?;
    let stem = records.file_stem().unwrap_or_default().to_string_lossy();
    let lines = BufReader::new(fs::File::open(records)?).lines();
    for (row, line) in lines.enumerate() {
        if cancelled.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
            return Err(AppError::Extract("任务已取消".into()));
        }
        let line = line?;
        if !line.contains("\"file_token\"") {
            continue;
        }
        let data: Value =
            serde_json::from_str(&line).map_err(|e| AppError::JsonParse(e.to_string()))?;
        let Some(id) = data["record_id"].as_str() else {
            continue;
        };
        let Some(fields) = data.as_object() else {
            continue;
        };
        for (field, value) in fields {
            if schema
                .as_ref()
                .and_then(|s| s["columns"][field]["field_type"].as_str())
                .is_some_and(|ty| ty != "attachment")
            {
                continue;
            }
            let Some(files) = value.as_array() else {
                continue;
            };
            for file in files {
                let Some(token) = file["file_token"].as_str().and_then(file_token) else {
                    continue;
                };
                let Some(name) = file["name"].as_str() else {
                    continue;
                };
                let kind = Kind::from_path(Path::new(name));
                if !kind.map_or_else(|| generic_name(name), |k| k.enabled(settings)) {
                    continue;
                }
                let item = Attachment {
                    kind,
                    source: Source::Document,
                    token: Some(token.clone()),
                    name: name.into(),
                    mime: String::new(),
                    size: file["size"].as_u64(),
                };
                let mut save = || -> AppResult<()> {
                    let temp = tempfile::Builder::new()
                        .prefix(".larkreader-")
                        .tempdir_in(parent)?;
                    let part = temp.path().join("attachment.part");
                    let data: MediaPreviewData =
                        lark::base_attachment(base, table, id, &token, &part, cancelled)?;
                    let Some((kind, corrected)) = item.check(&part, &data)? else {
                        return Ok(());
                    };
                    if !kind.enabled(settings) {
                        return Ok(());
                    }
                    let folder = kind.dir_name(&stem);
                    let saved = match kind {
                        Kind::Video => &mut result.videos,
                        Kind::Audio => &mut result.audio,
                    };
                    let (file_stem, ext) = corrected
                        .rsplit_once('.')
                        .ok_or_else(|| AppError::Extract("附件后缀无效".into()))?;
                    let filename = format!(
                        "行{:04}_{:02}_{}.{ext}",
                        row + 1,
                        saved.len() + 1,
                        markdown::safe_filename(file_stem)
                    );
                    fs::create_dir_all(parent.join(&folder))?;
                    fs::rename(part, parent.join(&folder).join(&filename))?;
                    saved.push(format!("{folder}/{filename}"));
                    Ok(())
                };
                if let Err(error) = save() {
                    if cancelled.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
                        return Err(error);
                    }
                    result.errors.push(format!(
                        "第 {} 行「{}」附件「{}」下载失败：{error}",
                        row + 1,
                        field,
                        name
                    ));
                }
            }
        }
    }
    Ok(result)
}
