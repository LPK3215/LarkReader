//! 飞书文档内嵌音视频。先于原生表格转换处理，避免单元格里的 source 标签被剥掉。
pub(crate) mod base;
use crate::error::{AppError, AppResult};
use crate::markdown;
use crate::models::{MediaPreviewData, Settings};
use pulldown_cmark::{Event, Parser, Tag};
use regex::Regex;
use std::collections::HashMap;
use std::fs;
use std::io::Read;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::LazyLock;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Video,
    Audio,
}

impl Kind {
    pub(crate) fn dir_name(self, filename: &str) -> String {
        let stem = filename.strip_suffix(".md").unwrap_or(filename);
        match self {
            Self::Video => format!("{stem}_videos"),
            Self::Audio => format!("{stem}_audio"),
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Video => "视频",
            Self::Audio => "音频",
        }
    }

    fn from_path(path: &Path) -> Option<Self> {
        Self::from_extension(&path.extension()?.to_str()?.to_ascii_lowercase())
    }

    fn from_extension(ext: &str) -> Option<Self> {
        match ext {
            "mp4" | "mov" | "m4v" | "webm" | "mkv" | "avi" | "flv" | "wmv" | "mpeg" | "mpg"
            | "3gp" | "3g2" | "ogv" | "ts" | "m2ts" | "mts" | "vob" | "rm" | "rmvb" | "video" => {
                Some(Self::Video)
            }
            "mp3" | "wav" | "wave" | "m4a" | "aac" | "flac" | "ogg" | "oga" | "opus" | "wma"
            | "aif" | "aiff" | "amr" | "awb" | "mka" | "weba" | "caf" | "ac3" | "m4b" | "mp2"
            | "audio" => Some(Self::Audio),
            _ => None,
        }
    }
}

pub(crate) fn has_media_extension(path: &Path) -> bool {
    Kind::from_path(path).is_some()
}

fn is_ts(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("ts"))
}

// 飞书把 MPEG-TS 和 TypeScript 都标为 text/vnd.trolltech.linguist。
// 检查五个连续传输包的同步字节和非保留的自适应字段控制位。
fn is_transport_stream(path: &Path) -> std::io::Result<bool> {
    let mut header = Vec::new();
    fs::File::open(path)?
        .take(5 * 204)
        .read_to_end(&mut header)?;
    Ok(is_transport_header(&header))
}

fn is_transport_header(header: &[u8]) -> bool {
    [(188, 0), (192, 4), (204, 0)]
        .iter()
        .any(|&(stride, offset)| {
            header.len() >= 5 * stride
                && (0..5).all(|i| {
                    let pos = i * stride + offset;
                    header[pos] == 0x47 && header[pos + 3] & 0x30 != 0
                })
        })
}

pub(crate) fn is_reader_media(path: &Path) -> std::io::Result<bool> {
    Ok(has_media_extension(path) && (!is_ts(path) || is_transport_stream(path)?))
}

fn extension(mime: &str) -> Option<&'static str> {
    Some(match mime {
        "audio/mpeg" | "audio/mp3" | "audio/x-mp3" => "mp3",
        "audio/mp4" | "audio/x-m4a" | "audio/m4a" => "m4a",
        "audio/wave" | "audio/wav" | "audio/x-wav" | "audio/vnd.wave" => "wav",
        "audio/aac" | "audio/x-aac" | "audio/aacp" => "aac",
        "audio/flac" | "audio/x-flac" => "flac",
        "audio/ogg" => "ogg",
        "audio/opus" => "opus",
        "audio/x-ms-wma" => "wma",
        "audio/x-aiff" | "audio/aiff" => "aiff",
        "audio/amr" => "amr",
        "audio/amr-wb" => "awb",
        "audio/webm" => "weba",
        "audio/x-matroska" => "mka",
        "audio/x-caf" => "caf",
        "audio/ac3" => "ac3",
        "video/mp4" => "mp4",
        "video/quicktime" => "mov",
        "video/x-m4v" => "m4v",
        "video/webm" => "webm",
        "video/x-matroska" => "mkv",
        "video/x-msvideo" | "video/avi" => "avi",
        "video/x-flv" => "flv",
        "video/x-ms-wmv" => "wmv",
        "video/mpeg" => "mpeg",
        "video/3gpp" => "3gp",
        "video/3gpp2" => "3g2",
        "video/ogg" => "ogv",
        "video/mp2t" => "m2ts",
        _ => return None,
    })
}

fn mime_type(value: &str) -> String {
    value
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase()
}

/// 媒体标签的 src 也可能是飞书 /file/ 链接。只取标识，下载仍走用户授权的 CLI。
fn file_token(value: &str) -> Option<String> {
    let value = value.trim();
    let token = if value.starts_with("https://") {
        let url = reqwest::Url::parse(value).ok()?;
        let host = url.host_str()?;
        if host != "feishu.cn" && !host.ends_with(".feishu.cn") {
            return None;
        }
        url.path()
            .strip_prefix("/file/")?
            .trim_end_matches('/')
            .to_string()
    } else {
        value.to_string()
    };
    (!token.is_empty()
        && !token.starts_with('-')
        && token
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-')))
    .then_some(token)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Source {
    Document,
    Drive,
}

impl Kind {
    fn enabled(self, settings: &Settings) -> bool {
        match self {
            Self::Video => settings.download_videos,
            Self::Audio => settings.download_audio,
        }
    }
}

fn generic_name(name: &str) -> bool {
    let ext = Path::new(name)
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("");
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "" | "bin" | "dat" | "tmp" | "file" | "blob"
    )
}

// 只读文件头，不能仅依据飞书按上传后缀生成的 MIME 判断。
// MP4/M4A、WMV/WMA、OGG/Opus 和 Matroska/WebM 等共享容器，避免误改已有的合法后缀。
fn detect(path: &Path, name: &str) -> std::io::Result<Option<(Kind, &'static str)>> {
    let mut header = Vec::new();
    fs::File::open(path)?.take(8192).read_to_end(&mut header)?;
    let ext = Path::new(name)
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let guess = if header.get(4..8) == Some(b"ftyp") && header.len() >= 12 {
        match &header[8..12] {
            b"M4A " | b"M4B " => "m4a",
            b"qt  " => "mov",
            b"M4V " => "m4v",
            b"isom" | b"iso2" | b"mp41" | b"mp42" | b"avc1"
                if matches!(ext.as_str(), "m4a" | "m4b") =>
            {
                "m4a"
            }
            b"isom" | b"iso2" | b"mp41" | b"mp42" | b"avc1" => "mp4",
            code if code.starts_with(b"3gp") => "3gp",
            _ => return Ok(None),
        }
    } else if header.starts_with(b"\x1a\x45\xdf\xa3") {
        if ext == "mka" || ext == "weba" {
            return Ok(None);
        }
        if header.windows(8).any(|w| w == b"matroska") {
            "mkv"
        } else {
            "webm"
        }
    } else if let Some(ty) = infer::get(&header) {
        if ty.mime_type() == "video/x-ms-wmv" && ext == "wma" {
            return Ok(None);
        }
        let Some(ext) = extension(ty.mime_type()) else {
            return Ok(None);
        };
        ext
    } else if is_transport_header(&header) {
        "ts"
    } else {
        return Ok(None);
    };
    Ok(Kind::from_extension(guess).map(|kind| (kind, guess)))
}

fn corrected_name(name: &str, kind: Kind, ext: &str) -> String {
    let path = Path::new(name);
    let existing = Kind::from_path(path);
    let current = path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let compatible = current == ext
        || matches!(
            (current.as_str(), ext),
            ("m4v" | "3gp" | "3g2", "mp4")
                | ("m4b", "m4a")
                | ("ogg" | "oga", "opus")
                | ("opus" | "oga", "ogg")
                | ("aif", "aiff")
                | ("wave", "wav")
                | ("mpg", "mpeg")
                | ("m2ts" | "mts", "ts")
        );
    if existing == Some(kind) && compatible {
        return name.to_owned();
    }
    let stem = if existing.is_some() || generic_name(name) {
        name.rsplit_once('.').map_or(name, |(stem, _)| stem)
    } else {
        name
    };
    format!("{stem}.{ext}")
}

pub(crate) fn standalone_filename(
    name: &str,
    file: &Path,
    mime: Option<&str>,
) -> AppResult<String> {
    if !generic_name(name) && !has_media_extension(Path::new(name)) {
        return Ok(name.to_owned());
    }
    if let Some((kind, ext)) = detect(file, name)? {
        return Ok(corrected_name(name, kind, ext));
    }
    if generic_name(name) {
        if let Some(ext) = mime.and_then(|s| extension(&mime_type(s))) {
            if let Some(kind) = Kind::from_extension(ext) {
                return Ok(corrected_name(name, kind, ext));
            }
        }
    }
    Ok(name.to_owned())
}

struct Attachment {
    source: Source,
    kind: Option<Kind>,
    name: String,
    mime: String,
    token: Option<String>,
    size: Option<u64>,
}

impl Attachment {
    fn link(label: &str, href: &str, settings: &Settings) -> Option<Self> {
        if !settings.download_audio && !settings.download_videos {
            return None;
        }
        let parsed = reqwest::Url::parse(href).ok()?;
        let host = parsed.host_str()?;
        if parsed.scheme() != "https" || (host != "feishu.cn" && !host.ends_with(".feishu.cn")) {
            return None;
        }
        let (path, token) = parsed.path().trim_matches('/').split_once('/')?;
        let token = file_token(token)?;
        match path {
            "file" => Self::drive(label, &token).or_else(|| {
                // 只有明确的飞书文件链接才查元数据。普通网页和无关类型的附件不下载。
                let name = crate::lark::drive_title(&token, "file").ok()?;
                if !generic_name(&name) && !has_media_extension(Path::new(&name)) {
                    return None;
                }
                Some(Self {
                    kind: Kind::from_path(Path::new(&name)),
                    name,
                    source: Source::Drive,
                    token: Some(token),
                    mime: String::new(),
                    size: None,
                })
            }),
            "wiki" if has_media_extension(Path::new(label)) => {
                let node = crate::lark::wiki_node_get(&token).ok()?;
                if node.obj_type.as_deref() != Some("file") {
                    return None;
                }
                Self::drive(node.title.as_deref().unwrap_or(label), &node.obj_token?)
            }
            _ => None,
        }
    }
    fn drive(name: &str, token: &str) -> Option<Self> {
        let name = name.trim();
        let kind = Kind::from_path(Path::new(name))?;
        Some(Self {
            source: Source::Drive,
            kind: Some(kind),
            name: name.to_owned(),
            token: Some(file_token(token)?),
            mime: String::new(),
            size: None,
        })
    }

    fn parse(tag: &str) -> Option<Self> {
        let attr = |key| markdown::attr_value(tag, key).filter(|v| !v.trim().is_empty());
        let tag_name = tag
            .split_whitespace()
            .next()?
            .trim_end_matches(['/', '>'])
            .to_ascii_lowercase();
        if tag_name == "<cite" {
            if attr("file-type")?.as_str() != "file" {
                return None;
            }
            return Self::drive(&attr("title")?, &attr("doc-id")?);
        }
        if tag_name == "<a" {
            let href = attr("href")?;
            if !href.starts_with("https://") {
                return None;
            }
            let label = tag.split_once('>')?.1.split_once('<')?.0;
            return Self::drive(label, &href);
        }
        let name = attr("name").map(|s| s.trim().to_owned());
        let mime = mime_type(&attr("mime").or_else(|| attr("type")).unwrap_or_default());
        if matches!(
            mime.as_str(),
            "audio/mpegurl"
                | "audio/x-mpegurl"
                | "application/vnd.apple.mpegurl"
                | "application/x-mpegurl"
                | "application/typescript"
                | "text/typescript"
        ) {
            return None;
        }
        let kind = if mime.starts_with("audio/") || tag_name == "<audio" {
            Some(Kind::Audio)
        } else if mime.starts_with("video/") || tag_name == "<video" {
            Some(Kind::Video)
        } else {
            Kind::from_path(Path::new(name.as_deref()?))
        };
        if kind.is_none()
            && !(matches!(
                mime.as_str(),
                "" | "application/octet-stream" | "binary/octet-stream"
            ) && generic_name(name.as_deref()?))
        {
            return None;
        }
        let name = name.unwrap_or_else(|| kind.map_or("附件", Kind::label).to_owned());
        let token = attr("token")
            .or_else(|| attr("file-token"))
            .or_else(|| attr("file_token"))
            .or_else(|| attr("src"))
            .or_else(|| attr("url"))
            .and_then(|s| file_token(&s));
        if token.is_none() && (kind.is_none() || is_ts(Path::new(&name))) {
            return None;
        }
        Some(Self {
            source: Source::Document,
            kind,
            name,
            mime,
            token,
            size: attr("size").and_then(|s| s.parse().ok()).filter(|n| *n > 0),
        })
    }

    fn ambiguous_ts(&self) -> bool {
        is_ts(Path::new(&self.name)) && !self.mime.starts_with("video/")
    }

    fn check(&self, part: &Path, data: &MediaPreviewData) -> AppResult<Option<(Kind, String)>> {
        let label = self.kind.map_or("附件", Kind::label);
        let meta = fs::metadata(part)?;
        let mime = mime_type(data.content_type.as_deref().unwrap_or(""));
        if !meta.is_file()
            || meta.len() == 0
            || mime.starts_with("image/")
            || (mime.starts_with("text/") && !is_ts(Path::new(&self.name)))
            || matches!(mime.as_str(), "application/json" | "application/pdf")
        {
            if self.kind.is_none() {
                return Ok(None);
            }
            return Err(AppError::Extract(format!("下载结果为空或不是{label}文件")));
        }
        for expected in [self.size, data.size_bytes].into_iter().flatten() {
            if meta.len() != expected {
                return Err(AppError::Extract(format!(
                    "{label}大小不符，预期 {expected} 字节，实际 {} 字节",
                    meta.len()
                )));
            }
        }
        if is_ts(Path::new(&self.name)) && !is_transport_stream(part)? {
            if self.ambiguous_ts() && !mime.starts_with("video/") {
                return Ok(None);
            }
            return Err(AppError::Extract("下载结果不是 MPEG-TS 传输流".into()));
        }
        if let Some((kind, ext)) = detect(part, &self.name)? {
            return Ok(Some((kind, corrected_name(&self.name, kind, ext))));
        }
        if (self.kind == Some(Kind::Video) && mime.starts_with("audio/"))
            || (self.kind == Some(Kind::Audio) && mime.starts_with("video/"))
        {
            return Err(AppError::Extract(format!("下载结果不是{label}文件")));
        }
        let Some(kind) = self.kind else {
            return Ok(None);
        };
        let name = if Kind::from_path(Path::new(&self.name)) == Some(kind) {
            self.name.clone()
        } else {
            let ext = extension(&mime)
                .or_else(|| extension(&self.mime))
                .unwrap_or(match kind {
                    Kind::Video => "video",
                    Kind::Audio => "audio",
                });
            corrected_name(&self.name, kind, ext)
        };
        Ok(Some((kind, name)))
    }
}

#[derive(Default)]
pub(crate) struct LocalMedia {
    pub videos: Vec<String>,
    pub audio: Vec<String>,
    pub errors: Vec<String>,
}

// 保留中文可读性，同时避免空格、括号、片段标记等破坏 Markdown 目标路径。
pub(crate) fn link_path(path: &str) -> String {
    let mut encoded = String::new();
    for ch in path.chars() {
        if ch.is_ascii() && !ch.is_ascii_alphanumeric() && !matches!(ch, '.' | '-' | '_' | '/') {
            encoded.push_str(&format!("%{:02X}", ch as u8));
        } else {
            encoded.push(ch);
        }
    }
    encoded
}

pub(crate) fn localize(
    content: &mut String,
    video_dir: &Path,
    audio_dir: &Path,
    settings: &Settings,
    cancelled: Option<&AtomicBool>,
    mut download: impl FnMut(Source, &str, &Path) -> AppResult<MediaPreviewData>,
) -> AppResult<LocalMedia> {
    // 只吞掉包着单个附件的整张卡片，避免删掉旁边的文字或另一个附件。
    static TAG: LazyLock<Regex> = LazyLock::new(|| {
        let source = r"<source(?:\s[^<>]*?)?/?>(?:\s*</source>)?";
        let player = |tag: &str| {
            format!(
                r"<{tag}(?:\s[^<>]*?)?/?>\s*{source}\s*</{tag}>|<{tag}(?:\s[^<>]*?)?/?>(?:\s*</{tag}>)?"
            )
        };
        let item = format!(
            r"(?:{source}|<cite\s[^<>]*?/?>(?:\s*</cite>)?|<a\s[^<>]*?>[^<>]*?</a>|<file\s[^<>]*?/?>(?:\s*</file>)?|{}|{})",
            player("video"),
            player("audio")
        );
        Regex::new(&format!(
            r"(?is)<figure(?:\s[^<>]*?)?>\s*({item})\s*</figure>|({item})"
        ))
        .unwrap()
    });
    let mut media = LocalMedia::default();
    if !TAG.is_match(content) && !content.contains("/file/") && !content.contains("/wiki/") {
        return Ok(media);
    }

    let mut code = markdown::fenced_code_ranges(content);
    let mut attachments = Vec::new();
    for (event, span) in Parser::new(content).into_offset_iter() {
        match event {
            Event::Code(_) | Event::Start(Tag::CodeBlock(_)) => code.push((span.start, span.end)),
            Event::Start(Tag::Link { dest_url, .. }) if dest_url.starts_with("https://") => {
                if let Some((label, _)) = content[span.clone()]
                    .strip_prefix('[')
                    .and_then(|s| s.rsplit_once("]("))
                {
                    if let Some(file) = Attachment::link(
                        &label.replace("\\[", "[").replace("\\]", "]"),
                        &dest_url,
                        settings,
                    ) {
                        attachments.push((span, file));
                    }
                }
            }
            _ => {}
        }
    }
    for caps in TAG.captures_iter(content) {
        let span = caps.get(0).unwrap().range();
        if code
            .iter()
            .any(|&(start, end)| start <= span.start && span.start < end)
        {
            continue;
        }
        let tag = caps.get(1).or_else(|| caps.get(2)).unwrap().as_str();
        if let Some(item) = Attachment::parse(tag) {
            attachments.push((span, item));
        }
    }
    attachments.sort_by_key(|(span, _)| span.start);
    #[derive(Clone)]
    enum Outcome {
        Local(Kind, String),
        Disabled(Kind),
        Failed,
        Other,
    }
    let mut seen = HashMap::new();
    let mut edits = Vec::new();
    let mut last_end = 0;
    for (attempt, (span, item)) in attachments.into_iter().enumerate() {
        if span.start < last_end {
            continue;
        }
        last_end = span.end;
        if cancelled.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
            return Err(AppError::Extract("任务已取消".into()));
        }
        let caption = if item.source == Source::Drive {
            content[span.clone()]
                .strip_prefix('[')
                .and_then(|s| s.rsplit_once("]("))
                .map(|p| p.0)
        } else {
            None
        };
        let label = markdown::safe_filename(caption.unwrap_or(&item.name))
            .replace('[', "\\[")
            .replace(']', "\\]");
        let key = item.token.as_ref().map(|t| (item.source, t.clone()));
        let mut save = || -> AppResult<Outcome> {
            if let Some(kind) = item.kind {
                if !kind.enabled(settings) {
                    return Ok(if item.ambiguous_ts() {
                        Outcome::Other
                    } else {
                        Outcome::Disabled(kind)
                    });
                }
            } else if !settings.download_videos && !settings.download_audio {
                return Ok(Outcome::Other);
            }
            let token = item
                .token
                .as_deref()
                .ok_or_else(|| AppError::Extract("缺少有效的飞书文件标识".into()))?;
            let part = video_dir.with_file_name(format!("media_{attempt:02}.part"));
            let data = download(item.source, token, &part)?;
            let Some((kind, name)) = item.check(&part, &data)? else {
                fs::remove_file(part)?;
                return Ok(Outcome::Other);
            };
            if !kind.enabled(settings) {
                fs::remove_file(part)?;
                return Ok(Outcome::Disabled(kind));
            }
            let (dir, files) = match kind {
                Kind::Video => (video_dir, &mut media.videos),
                Kind::Audio => (audio_dir, &mut media.audio),
            };
            let (stem, ext) = name
                .rsplit_once('.')
                .ok_or_else(|| AppError::Extract("音视频文件没有可用后缀".into()))?;
            let file = format!(
                "{:02}_{}.{ext}",
                files.len() + 1,
                markdown::safe_filename(stem)
            );
            fs::create_dir_all(dir)?;
            fs::rename(part, dir.join(&file))?;
            let folder = dir.file_name().unwrap_or_default().to_string_lossy();
            let link = link_path(&format!("{folder}/{file}"));
            files.push(file);
            Ok(Outcome::Local(kind, link))
        };
        let kind = item.kind.map_or("附件", Kind::label);
        let result = if let Some(cached) = key.as_ref().and_then(|k| seen.get(k)).cloned() {
            cached
        } else {
            let result = save().unwrap_or_else(|error| {
                let message = format!("内嵌{kind}「{label}」下载失败：{error}");
                crate::logger::warn(&message);
                media.errors.push(message);
                Outcome::Failed
            });
            if let Some(key) = key {
                seen.insert(key, result.clone());
            }
            result
        };
        let replacement = match result {
            Outcome::Local(actual, link) => format!("[{}：{label}]({link})", actual.label()),
            Outcome::Disabled(actual) => format!("{0}「{label}」（已关闭{0}下载）", actual.label()),
            Outcome::Failed => format!("{kind}「{label}」（下载失败，请在飞书中查看）"),
            Outcome::Other => continue,
        };
        edits.push((span, replacement));
    }
    for (span, text) in edits.into_iter().rev() {
        content.replace_range(span, &text);
    }
    Ok(media)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(_: &str, target: &Path) -> AppResult<MediaPreviewData> {
        fs::write(target, b"original")?;
        Ok(MediaPreviewData {
            saved_path: Some(target.to_string_lossy().into_owned()),
            content_type: Some("application/octet-stream".into()),
            size_bytes: Some(8),
        })
    }

    #[test]
    fn file_urls_are_limited_to_feishu_tokens() {
        assert_eq!(
            file_token("https://tenant.feishu.cn/file/abc_123?x=1#t").as_deref(),
            Some("abc_123")
        );
        assert_eq!(file_token("https://outsidefeishu.cn/file/abc"), None);
        assert_eq!(file_token("https://feishu.cn/wiki/abc"), None);
        assert_eq!(file_token("https://feishu.cn/file/abc/other"), None);
        assert_eq!(file_token("--option"), None);
    }

    #[test]
    fn localizes_cards_inline_and_table_videos_once_per_token() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join(Kind::Video.dir_name("第一课 (2).md"));
        let mut md = r#"<figure view-type="Preview">
<source name="第 [1] #100%.MP4" size="8" token="A" mime="video/mp4"/>
</figure>

行内 <source token='A' name='另一标题.mp4'></source> 保留

<table><tr><td><figure view-type="Card"><source token="B" name="第 [1] #100%.MP4"/></figure></td></tr></table>

<video><source type="video/quicktime; codecs=avc1" token="C" name="无后缀"/></video>"#.to_string();
        let mut calls = Vec::new();
        let result = localize(
            &mut md,
            &dir,
            &tmp.path().join("x_audio"),
            &Settings::default(),
            None,
            |_, token, path| {
                calls.push(token.to_owned());
                sample(token, path)
            },
        )
        .unwrap();
        assert_eq!(calls, ["A", "B", "C"]);
        assert!(result.errors.is_empty());
        assert_eq!(
            result.videos,
            [
                "01_第 [1] #100%.MP4",
                "02_第 [1] #100%.MP4",
                "03_无后缀.mov"
            ]
        );
        for file in result.videos {
            assert_eq!(fs::read(dir.join(file)).unwrap(), b"original");
        }
        assert_eq!(
            md.matches("第一课%20%282%29_videos/01_第%20%5B1%5D%20%23100%25.MP4")
                .count(),
            2
        );
        assert!(md.contains("行内 [视频：另一标题.mp4]") && md.contains(" 保留"));
        assert!(!md.contains("<figure") && !md.contains("<source") && !md.contains("</video>"));
        let table = markdown::html_table_to_markdown(&md, |_, _| unreachable!()).unwrap();
        assert!(table.contains("_videos/02_"));
    }

    #[test]
    fn audio_and_video_have_independent_folders_and_switches() {
        let source = r#"<figure view-type="Preview"><source name="录音 #1.WAV" mime="audio/x-wav" token="A"/></figure>
<file name="演示.mp4" token="V"/>
行内 <audio><source name="会议" type="audio/mp4; codecs=mp4a" token="B"/></audio>
<table><tr><td><source name="重复.wav" token="A"/></td></tr></table>
<audio name="录音 #1.WAV" file-token="C"></audio>
<source name="列表.m3u8" mime="audio/x-mpegurl" token="playlist"/>"#;
        for (download_audio, download_videos) in
            [(true, true), (true, false), (false, true), (false, false)]
        {
            let tmp = tempfile::tempdir().unwrap();
            let audio = tmp.path().join("x_audio");
            let videos = tmp.path().join("x_videos");
            let mut md = source.to_owned();
            let settings = Settings {
                download_audio,
                download_videos,
                ..Settings::default()
            };
            let mut calls = Vec::new();
            let media = localize(
                &mut md,
                &videos,
                &audio,
                &settings,
                None,
                |_, token, path| {
                    calls.push(token.to_owned());
                    sample(token, path)
                },
            )
            .unwrap();
            assert!(media.errors.is_empty());
            assert_eq!(calls.len(), media.audio.len() + media.videos.len());
            assert_eq!(audio.exists(), download_audio);
            assert_eq!(videos.exists(), download_videos);
            assert!(md.contains("列表.m3u8") && !calls.iter().any(|t| t == "playlist"));
            if download_audio {
                assert_eq!(
                    media.audio,
                    ["01_录音 #1.WAV", "02_会议.m4a", "03_录音 #1.WAV"]
                );
                assert_eq!(md.matches("x_audio/01_录音%20%231.WAV").count(), 2);
                assert_eq!(md.matches("[音频：").count(), 4);
                assert_eq!(fs::read_dir(&audio).unwrap().count(), 3);
            } else {
                assert_eq!(md.matches("已关闭音频下载").count(), 4);
                assert!(media.audio.is_empty());
            }
            if download_videos {
                assert_eq!(media.videos, ["01_演示.mp4"]);
            } else {
                assert!(md.contains("已关闭视频下载") && media.videos.is_empty());
            }
        }
    }

    #[test]
    fn audio_rejects_wrong_content_and_truncation_without_losing_good_files() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("x_audio");
        let mut md = r#"<audio token="bad" name="伪装.mp3"/>
<source token="short" name="不完整.wav" size="100"/>
<source token="good" name="语音.amr" mime="audio/AMR"/>"#
            .to_string();
        let result = localize(
            &mut md,
            &tmp.path().join("x_videos"),
            &dir,
            &Settings::default(),
            None,
            |_, token, path| {
                let mut data = sample(token, path)?;
                data.content_type = Some(
                    if token == "bad" {
                        "video/mp4"
                    } else {
                        "audio/amr"
                    }
                    .into(),
                );
                Ok(data)
            },
        )
        .unwrap();
        assert_eq!(result.errors.len(), 2);
        assert_eq!(result.audio, ["01_语音.amr"]);
        assert_eq!(fs::read_dir(dir).unwrap().count(), 1);
        assert_eq!(md.matches("下载失败").count(), 2);
        assert_eq!(md.matches("x_audio/").count(), 1);
    }

    #[test]
    fn distinguishes_transport_streams_from_source_code_with_same_mime() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("x_videos");
        let source = r#"<source name="代码.ts" mime="text/vnd.trolltech.linguist; charset=utf-8" token="code"/>"#;
        let video = r#"<source name="录像.TS" mime="text/vnd.trolltech.linguist; charset=utf-8" token="stream"/>"#;
        let mut md = format!("{source}\n{video}\n{source}");
        let raw = md.clone();
        localize(
            &mut md,
            &dir,
            &tmp.path().join("x_audio"),
            &Settings {
                download_videos: false,
                ..Settings::default()
            },
            None,
            |_, _, _| unreachable!(),
        )
        .unwrap();
        assert_eq!(md, raw);
        let mut calls = Vec::new();
        let result = localize(
            &mut md,
            &dir,
            &tmp.path().join("x_audio"),
            &Settings::default(),
            None,
            |_, token, path| {
                calls.push(token.to_string());
                let mut bytes = vec![b'G'; 188 * 6];
                if token == "stream" {
                    for packet in bytes.chunks_mut(188) {
                        packet[..4].copy_from_slice(&[0x47, 0, 0, 0x10]);
                    }
                }
                fs::write(path, bytes)?;
                Ok(MediaPreviewData {
                    saved_path: None,
                    content_type: Some("text/vnd.trolltech.linguist".into()),
                    size_bytes: None,
                })
            },
        )
        .unwrap();
        assert_eq!(calls, ["code", "stream"]);
        assert!(result.errors.is_empty());
        assert_eq!(result.videos, ["01_录像.TS"]);
        assert!(is_reader_media(&dir.join("01_录像.TS")).unwrap());
        assert_eq!(md.matches(source).count(), 2);
        assert!(md.contains("](x_videos/01_录像.TS)"));
        assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 1);
    }

    #[test]
    fn ignores_other_attachments_and_code_examples() {
        let raw = "<figure><source name=\"附件.pdf\" token=\"pdf\"/></figure>\n\n<source mime=\"text/csv\" name=\"例子.csv\" token=\"a\"/>\n\n~~~xml\n<video token=\"A\"/>\n~~~\n\n示例 `<source name=\"片.mp4\" token=\"B\"/>`";
        let mut md = raw.to_string();
        let tmp = tempfile::tempdir().unwrap();
        localize(
            &mut md,
            &tmp.path().join("x_videos"),
            &tmp.path().join("x_audio"),
            &Settings::default(),
            None,
            |_, _, _| unreachable!(),
        )
        .unwrap();
        assert_eq!(md, raw);
    }

    #[test]
    fn reports_missing_tokens_partial_downloads_and_covers_without_broken_links() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("x_videos");
        let mut md = r#"<source name="无标识.mp4"/>
<video src="https://example.org/clip.mp4"></video>
<file name="不完整.mp4" token="short" size="1234"/>
<video name="拒绝.mov" token="denied"/>
<video name="封面.mkv" token="cover"/>
<video name="无内容.mp4" token="empty"/>
<source name="安全.mp4" token="good"/>"#
            .to_string();
        let result = localize(
            &mut md,
            &dir,
            &tmp.path().join("x_audio"),
            &Settings::default(),
            None,
            |_, token, path| {
                let mut data = sample(token, path)?;
                match token {
                    "short" | "good" => {}
                    "denied" => return Err(AppError::Extract("无权限".into())),
                    "cover" => data.content_type = Some("image/jpeg".into()),
                    "empty" => fs::write(path, b"")?,
                    _ => panic!("无效 token 被发送"),
                }
                Ok(data)
            },
        )
        .unwrap();
        assert_eq!(result.errors.len(), 6);
        assert!(result.errors.iter().any(|e| e.contains("无权限")));
        assert_eq!(md.matches("下载失败").count(), 6);
        assert_eq!(md.matches("_videos/").count(), 1);
        assert_eq!(fs::read_dir(dir).unwrap().count(), 1);
    }

    #[test]
    fn disabled_and_cancelled_do_not_request_media() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("x_videos");
        let mut md = r#"<source name="开场.mp4" token="A"/>"#.to_string();
        let flag = AtomicBool::new(true);
        assert!(localize(
            &mut md,
            &dir,
            &tmp.path().join("x_audio"),
            &Settings::default(),
            Some(&flag),
            |_, _, _| unreachable!()
        )
        .is_err());
        let result = localize(
            &mut md,
            &dir,
            &tmp.path().join("x_audio"),
            &Settings {
                download_videos: false,
                ..Settings::default()
            },
            None,
            |_, _, _| unreachable!(),
        )
        .unwrap();
        assert!(md.contains("开场.mp4") && md.contains("已关闭视频下载"));
        assert!(!dir.exists() && result.errors.is_empty());
    }
}
