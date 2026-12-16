//! lark-cli 调用封装
//!
//! 直接参考 Python MVP (extract_generic.py) 的实现方式：
//! subprocess.run → json.loads → 检查 ok → 取 data
//! 不加多余的 --format json，不加 --overwrite，简单直接。

use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use std::time::Instant;
use wait_timeout::ChildExt;

use crate::error::{AppError, AppResult};
use crate::models::{LarkResponse, ScopeCheck};

/// 需要清除的干扰环境变量
const ENV_TO_REMOVE: &[&str] = &["HERMES_HOME", "OPENCLAW_HOME", "LARK_CHANNEL"];

/// 构造一个已清理干扰环境变量的 lark-cli Command
///
/// Windows 上额外设置 CREATE_NO_WINDOW，避免每次调用都弹出 cmd.exe 黑框。
/// 在 PATH 各目录中解析命令的真实绝对路径（Windows 按 .cmd/.bat/.exe 顺序）。
///
/// 应用由不同方式启动时，子进程对无扩展名命令（npm / lark-cli）的解析依赖
/// 继承而来的 PATH，偶发 "program not found"。这里解析出绝对路径后显式传入，
/// 彻底规避该问题。找不到时原样返回（保持旧有报错行为）。
pub(crate) fn resolve_on_path(name: &str) -> std::path::PathBuf {
    let direct = std::path::PathBuf::from(name);
    if direct.is_file() {
        return direct;
    }
    let exts: &[&str] = if cfg!(windows) {
        &["cmd", "bat", "exe"]
    } else {
        &[""]
    };
    if let Some(paths) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&paths) {
            for ext in exts {
                let candidate = dir.join(if ext.is_empty() {
                    name.to_string()
                } else {
                    format!("{name}.{ext}")
                });
                if candidate.is_file() {
                    return candidate;
                }
            }
        }
    }
    direct
}

fn build_command() -> Command {
    let lark_bin = if cfg!(windows) {
        "lark-cli.cmd"
    } else {
        "lark-cli"
    };
    let mut cmd = Command::new(resolve_on_path(lark_bin));
    for env in ENV_TO_REMOVE {
        cmd.env_remove(env);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // CREATE_NO_WINDOW：禁止子进程创建可见控制台窗口
        cmd.creation_flags(0x08000000);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // 让子进程成为独立进程组组长，超时/取消时才能按负 PID 整组终止
        // （见 kill_process_tree）。
        cmd.process_group(0);
    }
    cmd
}

/// 终止 lark-cli 进程及其整棵进程树。
///
/// 在 Windows 上 `lark-cli.cmd` 会被 std 以 cmd.exe 包装执行，cmd 再拉起
/// node(scripts/run.js) 与真正的 cli 进程；直接 `Child::kill()` 只杀掉
/// cmd 外壳，node 会变成孤儿继续在后台轮询——这正是 device-code 登录
/// 超时/取消后僵尸堆积的源头。无论系统工具是否成功，最后再兜底直接
/// kill 直接子进程。
///
/// - Windows：`taskkill /PID <pid> /T /F`（/T 终止整棵进程树）
/// - Unix：向进程组发 SIGKILL（负 PID，进程组号 == 组长 PID）
fn kill_process_tree(child: &mut std::process::Child) {
    let pid = child.id();
    #[cfg(windows)]
    {
        let _ = Command::new("taskkill")
            .args(["/PID", &pid.to_string(), "/T", "/F"])
            .status();
    }
    #[cfg(unix)]
    {
        let _ = Command::new("kill")
            .arg("-KILL")
            .arg(format!("-{}", pid))
            .status();
    }
    let _ = child.kill();
}

/// 从输出字符串中提取 JSON 部分
///
/// lark-cli 有时在 JSON 前输出日志行如 `[lark-cli] xxx`，
/// 找到第一个 `{` 开始截取
fn extract_json(stdout: &str) -> &str {
    let trimmed = stdout.trim();
    if trimmed.starts_with('{') || trimmed.starts_with('[') {
        return trimmed;
    }
    if let Some(pos) = trimmed.find('{') {
        return &trimmed[pos..];
    }
    trimmed
}

/// 从一行输出中提取第一个 http(s) 链接（大小写不敏感）。
///
/// 用于提取 `config init --new` 打印的浏览器创建向导 URL。输出可能带 ANSI
/// 颜色码与行尾标点，因此只截取 URL 合法字符段，并在结尾去掉可能混入的标点。
pub fn extract_first_url(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut lower = bytes.to_vec();
    for b in lower.iter_mut() {
        b.make_ascii_lowercase();
    }
    let mut i = 0;
    while i < lower.len() {
        let scheme_len = if lower[i..].starts_with(b"https://") {
            8
        } else if lower[i..].starts_with(b"http://") {
            7
        } else {
            i += 1;
            continue;
        };
        let start = i;
        let mut end = start + scheme_len;
        while end < bytes.len() {
            let c = bytes[end];
            // 只收 URL 合法字符；遇到引号/括号/空白/ANSI 转义等即停
            let ok = c.is_ascii_graphic()
                && !matches!(
                    c,
                    b'"' | b'\''
                        | b'`'
                        | b'<'
                        | b'>'
                        | b'\\'
                        | b'('
                        | b')'
                        | b'['
                        | b']'
                        | b'{'
                        | b'}'
                        | b','
                        | b';'
                );
            if !ok {
                break;
            }
            end += 1;
        }
        // 去掉结尾常见的标点/斜杠
        let mut trimmed_end = end;
        while trimmed_end > start + scheme_len
            && matches!(bytes[trimmed_end - 1], b'.' | b'/' | b'?' | b'#' | b':')
        {
            trimmed_end -= 1;
        }
        if trimmed_end > start + scheme_len {
            return Some(text[start..trimmed_end].to_string());
        }
        i = end;
    }
    None
}

/// 执行 lark-cli 命令，返回 stdout 字符串
///
/// - 自动清除 HERMES_HOME 等干扰变量
/// - 检查退出码，非零则报错
/// - 退出码为 0 时检查 JSON 的 ok 字段
fn run_lark_with_timeout(
    args: &[&str],
    timeout: Duration,
    cancelled: Option<&AtomicBool>,
) -> AppResult<String> {
    run_lark_in(args, timeout, cancelled, None)
}

/// lark-cli 的原始执行结果：不做 `ok` / 退出码判定，交给调用方决定怎么解释。
///
/// 存在的理由：授权范围巡检要读 `ok:false` 响应体里的 `missing_scopes`，
/// 而严格入口会把它转成一句话错误、丢掉结构。见 `parse_scope_check`。
struct RawRun {
    success: bool,
    stdout: String,
    stderr: String,
}

/// 带工作目录的执行入口（原始输出版）。
///
/// lark-cli 1.0.93 对写类命令（media-preview / workbook-export / record-list 等）有
/// 输出路径白名单：只允许写入当前工作目录、系统临时目录或用户 home 下的 files 目录，
/// 其余绝对路径一律报 `unsafe output path`。因此在写文件前把子进程 cwd 设为
/// 输出目标的所在目录，使该目录本身成为白名单内的当前目录。
fn run_lark_raw_in(
    args: &[&str],
    timeout: Duration,
    cancelled: Option<&AtomicBool>,
    current_dir: Option<&Path>,
) -> AppResult<RawRun> {
    let mut command = build_command();
    if let Some(dir) = current_dir {
        command.current_dir(dir);
    }
    let mut child = command
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| AppError::LarkCliNotFound(e.to_string()))?;
    let mut stdout_pipe = child
        .stdout
        .take()
        .ok_or_else(|| AppError::Other("无法读取 lark-cli stdout".to_string()))?;
    let mut stderr_pipe = child
        .stderr
        .take()
        .ok_or_else(|| AppError::Other("无法读取 lark-cli stderr".to_string()))?;
    let stdout_reader = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        stdout_pipe.read_to_end(&mut bytes).map(|_| bytes)
    });
    let stderr_reader = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        stderr_pipe.read_to_end(&mut bytes).map(|_| bytes)
    });
    let started = Instant::now();
    let status: ExitStatus = loop {
        if cancelled.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
            kill_process_tree(&mut child);
            let _ = child.wait();
            let _ = stdout_reader.join();
            let _ = stderr_reader.join();
            return Err(AppError::Extract("任务已取消".to_string()));
        }
        if let Some(status) = child
            .wait_timeout(Duration::from_millis(200))
            .map_err(AppError::Io)?
        {
            break status;
        }
        if started.elapsed() >= timeout {
            kill_process_tree(&mut child);
            let _ = child.wait();
            let _ = stdout_reader.join();
            let _ = stderr_reader.join();
            return Err(AppError::CommandTimeout(timeout.as_secs()));
        }
    };
    let stdout = stdout_reader
        .join()
        .map_err(|_| AppError::Other("读取 stdout 的线程异常退出".to_string()))??;
    let stderr = stderr_reader
        .join()
        .map_err(|_| AppError::Other("读取 stderr 的线程异常退出".to_string()))??;
    let stdout = String::from_utf8_lossy(&stdout).to_string();
    let stderr = String::from_utf8_lossy(&stderr).to_string();

    Ok(RawRun {
        success: status.success(),
        stdout,
        stderr,
    })
}

/// 严格执行入口：非零退出码与 `ok:false` 一律转成中文错误。
fn run_lark_in(
    args: &[&str],
    timeout: Duration,
    cancelled: Option<&AtomicBool>,
    current_dir: Option<&Path>,
) -> AppResult<String> {
    let raw = run_lark_raw_in(args, timeout, cancelled, current_dir)?;

    if !raw.success {
        // 非零退出码：尝试从 stdout 和 stderr 中解析 JSON 错误
        for text in [&raw.stdout, &raw.stderr] {
            let json_str = extract_json(text);
            if let Ok(resp) = serde_json::from_str::<LarkResponse>(json_str) {
                if !resp.ok {
                    let err_msg = format_lark_error(&resp.error, resp.code, args);
                    return Err(AppError::LarkCliResponse(err_msg));
                }
            }
        }
        // JSON 解析失败，返回原始错误
        let msg = if !raw.stderr.is_empty() {
            &raw.stderr
        } else {
            &raw.stdout
        };
        return Err(AppError::LarkCliError(msg.trim().to_string()));
    }

    // 退出码为 0 时也要检查 ok 字段（lark-cli 有时退出码 0 但 ok=false）
    let json_str = extract_json(&raw.stdout);
    if let Ok(resp) = serde_json::from_str::<LarkResponse>(json_str) {
        if !resp.ok {
            let err_msg = format_lark_error(&resp.error, resp.code, args);
            return Err(AppError::LarkCliResponse(err_msg));
        }
    }

    Ok(raw.stdout)
}

pub fn run_lark(args: &[&str]) -> AppResult<String> {
    run_lark_with_timeout(args, Duration::from_secs(120), None)
}

/// 取输出路径的父目录作为写类命令的工作目录（仅当该目录真实存在时）。
///
/// 目录不存在时返回 None，退化为不设置 cwd（保持旧行为）。
fn write_dir_of(output_path: &str) -> Option<PathBuf> {
    let parent = Path::new(output_path).parent()?;
    if parent.as_os_str().is_empty() || parent.as_os_str() == "." {
        None
    } else if parent.is_dir() {
        Some(parent.to_path_buf())
    } else {
        None
    }
}

fn run_lark_quick(args: &[&str]) -> AppResult<String> {
    run_lark_with_timeout(args, Duration::from_secs(15), None)
}

fn run_lark_interactive(args: &[&str]) -> AppResult<String> {
    run_lark_with_timeout(args, Duration::from_secs(600), None)
}

/// 执行 lark-cli 命令，解析 JSON，返回 data 字段
///
/// 对应 Python: data = json.loads(result.stdout); data["data"]
pub fn run_lark_get_data(args: &[&str]) -> AppResult<serde_json::Value> {
    let mut last_error = None;
    for attempt in 0..3 {
        match run_lark(args).and_then(|stdout| {
            let json_str = extract_json(&stdout);
            let resp: LarkResponse = serde_json::from_str(json_str)
                .map_err(|e| AppError::JsonParse(format!("JSON 解析失败: {}", e)))?;
            resp.data
                .ok_or_else(|| AppError::LarkCliResponse("响应中缺少 data 字段".to_string()))
        }) {
            Ok(data) => return Ok(data),
            Err(error) if attempt < 2 && is_retryable_cli_error(&error) => {
                last_error = Some(error);
                std::thread::sleep(Duration::from_secs(1 << attempt));
            }
            Err(error) => return Err(error),
        }
    }
    Err(last_error.unwrap_or_else(|| AppError::Other("命令重试失败".to_string())))
}

fn is_retryable_cli_error(error: &AppError) -> bool {
    match error {
        AppError::CommandTimeout(_) | AppError::Http(_) => true,
        AppError::LarkCliError(message) | AppError::LarkCliResponse(message) => {
            let message = message.to_ascii_lowercase();
            message.contains("network")
                || message.contains("connection")
                || message.contains("rate")
                || message.contains("too many")
                || message.contains("temporar")
                || message.contains("网络")
                || message.contains("频繁")
        }
        _ => false,
    }
}

/// 1.0.93 的素材下载有两步。明确的 auth_result=false 和最终下载 HTTP 403
/// 不能都归为 token 缺 scope，尤其是别人分享的可预览文档。
fn media_permission_message(
    message: &str,
    subtype: &str,
    code: Option<i64>,
    has_missing_scopes: bool,
) -> Option<String> {
    let lower = message.to_ascii_lowercase();
    let text = if has_missing_scopes
        || matches!(code, Some(99991672 | 99991676 | 99991679))
        || matches!(
            subtype,
            "missing_scope" | "insufficient_scope" | "scope_not_enabled"
        ) {
        "音视频原件下载缺少应用或用户授权。请在「飞书终端」检查缺项，确认应用已开通后再重新授权。"
    } else if code == Some(1069902)
        || lower.contains("does not have export permission for this document media")
    {
        "飞书确认当前账号无权导出这份音视频原件。能在线播放不代表能下载，请联系分享者确认原件下载权限。"
    } else if code == Some(403)
        || subtype == "permission_denied"
        || lower.contains("permission")
        || lower.contains("403")
        || lower.contains("forbidden")
        || lower.contains("access_denied")
    {
        "飞书拒绝下载音视频原件。请先检查「飞书终端 → 授权范围」。若授权齐全，请联系分享者确认是否允许下载原件。"
    } else {
        return None;
    };
    Some(text.to_string())
}

/// 将 lark-cli 错误转换为用户友好的中文提示
fn format_lark_error(
    error: &Option<serde_json::Value>,
    code: Option<i32>,
    args: &[&str],
) -> String {
    let top_code = code.map(i64::from);
    let detail = error.as_ref().and_then(|e| e.as_object());
    let error_code = detail
        .and_then(|obj| obj.get("code"))
        .and_then(|v| v.as_i64().or_else(|| v.as_str()?.parse().ok()))
        .or(top_code);
    if args.starts_with(&["docs", "+media-download"]) {
        let message = error
            .as_ref()
            .and_then(|e| e.as_str().or_else(|| e.get("message")?.as_str()))
            .unwrap_or_default();
        let subtype = detail
            .and_then(|obj| obj.get("subtype")?.as_str())
            .unwrap_or_default();
        let missing = detail
            .and_then(|obj| obj.get("missing_scopes")?.as_array())
            .is_some_and(|scopes| !scopes.is_empty());
        if let Some(base) = media_permission_message(message, subtype, error_code, missing) {
            return append_permission_details(base, detail, error_code);
        }
    }
    match error {
        Some(serde_json::Value::String(s)) => translate_error_message(s),
        Some(serde_json::Value::Object(obj)) => {
            let error_type = obj.get("type").and_then(|v| v.as_str()).unwrap_or("");
            let subtype = obj.get("subtype").and_then(|v| v.as_str()).unwrap_or("");
            let message = obj.get("message").and_then(|v| v.as_str()).unwrap_or("");
            let base = match (error_type, subtype) {
                ("authentication", "token_missing") | ("authentication", "token_expired") => {
                    "飞书未登录或登录已过期，请重新登录飞书账号。".to_string()
                }
                ("authentication", _) => {
                    format!("飞书认证失败：{}，请重新登录。", message)
                }
                ("rate_limit", _) => "请求过于频繁，请稍后再试。".to_string(),
                ("not_found", _) => "文档不存在或链接无效，请检查链接是否正确。".to_string(),
                _ => {
                    if !message.is_empty() {
                        translate_error_message(message)
                    } else if let Some(c) = code {
                        format!("操作失败，错误码：{}", c)
                    } else {
                        "操作失败，请稍后重试。".to_string()
                    }
                }
            };
            // 权限类错误会额外带 missing_scopes / console_url，
            // 这是用户唯一的可操作出口，必须一并透出。
            with_permission_hints(base, obj, error_code)
        }
        _ => {
            if let Some(c) = code {
                format!("操作失败，错误码：{}", c)
            } else {
                "操作失败，原因未知。".to_string()
            }
        }
    }
}

/// 把 lark-cli 权限错误里的可操作信息追加到提示末尾。
///
/// 按 2026-10-09 的实测区分三类（同一句英文 message，处置完全不同，不能混为一谈）：
///
/// | 错误码 | 含义 | 用户该做什么 |
/// |---|---|---|
/// | `99991679` | 缺 OpenAPI scope（应用授权层） | 按 `missing_scopes` / `console_url` 补齐后重新登录 |
/// | `1069902` | **文档级**不允许导出/下载，或该账号只有阅读权限 | 与应用授权无关！需文档所有者放开导出，或改用有权限的账号 |
/// | `1063002` | 连文档的权限设置都无权读 → 当前身份不是所有者/管理者 | 用所有者账号操作，或请所有者授权 |
///
/// 另外无论哪类都补出 `错误码` 与 `log_id`：这两项是官方排查入口（服务端日志/工单/
/// troubleshooter URL）的必需参数，此前被丢弃，用户与维护者都只能靠猜。
fn with_permission_hints(
    base: String,
    obj: &serde_json::Map<String, serde_json::Value>,
    code: Option<i64>,
) -> String {
    let mut out = base;
    match code {
        Some(1069902) => out.push_str(
            "\n这是**文档级**限制：当前账号读得到该文档，但该文档不允许导出 / 下载\
             （或者你只有阅读权限）。请让文档所有者在「⋯ → 权限设置」里放开导出 / 下载，\
             或改用有权限的账号。它与应用授权（scope）无关，补权限也不会生效。",
        ),
        Some(1063002) => out.push_str(
            "\n当前账号连该文档的权限设置都无权读取：多半你不是文档的所有者 / 管理者。\
             请用所有者账号导出，或让所有者给你放开权限。",
        ),
        Some(99991672) => out.push_str("\n飞书应用尚未开通所需权限，请联系应用管理员。"),
        Some(99991676 | 99991679) => {
            out.push_str("\n当前登录授权不包含所需权限，请检查应用配置并重新授权。")
        }
        _ => {}
    }

    append_permission_details(out, Some(obj), code)
}

fn append_permission_details(
    mut out: String,
    detail: Option<&serde_json::Map<String, serde_json::Value>>,
    code: Option<i64>,
) -> String {
    if let Some(scopes) = detail.and_then(|obj| obj.get("missing_scopes")?.as_array()) {
        let missing: Vec<_> = scopes.iter().filter_map(|v| v.as_str()).collect();
        if !missing.is_empty() {
            out.push_str(&format!(
                "\n缺少的权限：{}。请在飞书开放平台的「权限管理」中核对。",
                missing.join("、")
            ));
        }
    }
    if let Some(url) = detail.and_then(|obj| obj.get("console_url")?.as_str()) {
        out.push_str(&format!("\n权限配置链接：{url}"));
    }
    if let Some(code) = code {
        out.push_str(&format!("（错误码 {code}）"));
    }
    if let Some(log_id) = detail.and_then(|obj| obj.get("log_id")?.as_str()) {
        out.push_str(&format!("（log_id {log_id}）"));
    }
    out
}

/// 翻译常见的英文错误消息为中文
fn translate_error_message(msg: &str) -> String {
    let msg = msg.trim();
    if msg.contains("hermes context")
        || msg.contains("OPENCLAW_HOME")
        || msg.contains("HERMES_HOME")
    {
        "检测到本机的 AI 工具环境变量（HERMES_HOME 等）干扰了 lark-cli。\
         请关闭相关 AI 工具后重启本应用再试。"
            .to_string()
    } else if msg.contains("authorization_pending") || msg.contains("slow_down") {
        "等待你在浏览器中完成授权。若授权页\"开通并授权\"点击无反应，\
         请换一个浏览器或无痕窗口重试（浏览器缓存/扩展可能导致提交静默失败）。"
            .to_string()
    } else if msg.contains("expired_token") {
        "授权链接已过期（有效期 10 分钟），请重新发起登录。".to_string()
    } else if msg.contains("access_denied") {
        "你在授权页拒绝或取消了授权，请重新登录。".to_string()
    } else if msg.contains("need_user_authorization") || msg.contains("token_missing") {
        "飞书未登录或登录已过期，请重新登录飞书账号。".to_string()
    } else if msg.contains("not found") || msg.contains("not exist") || msg.contains("Invalid") {
        "文档不存在或链接无效，请检查链接是否正确。".to_string()
    } else if msg.contains("rate_limit") || msg.contains("too many") {
        "请求过于频繁，请稍后再试。".to_string()
    } else if msg.contains("network") || msg.contains("connection") {
        "网络连接失败，请检查网络后重试。".to_string()
    } else if msg.contains("lacks permission")
        || msg.contains("no permission")
        || msg.contains("permission denied")
        || msg.contains("insufficient permission")
        || msg.contains("forbidden")
    {
        "飞书拒绝了本次请求。表格 / 多维表格导出失败常见两类原因：\
         ① 应用授权缺「导出云文档」权限点（docs:document:export，等价 drive:export:readonly）；\
         ② **文档本身**不允许导出 / 下载，或你的账号只有阅读权限（服务端错误码 1069902）——\
         这一类与应用授权无关，需请文档所有者放开导出权限，或改用有权限的账号。"
            .to_string()
    } else {
        msg.to_string()
    }
}

// ============================================================================
// 具体命令封装 — 直接对应 Python 参考代码的命令参数
// ============================================================================

/// 执行 `lark-cli whoami`
///
/// 返回 (identity, token_status, user_name)
pub fn whoami() -> AppResult<(String, String, Option<String>)> {
    // 必须显式 --as user：不指定时 lark-cli 走 auto_detect，而 app 自身可取
    // bot token，auto 会选中 bot（identity="bot", tokenStatus="ready"），
    // 导致后端按 identity=="user" 判定登录时，用户已授权仍被认为未登录。
    // 本项目所有业务命令（docs/sheets/drive/base）都以 --as user 身份执行，
    // 登录状态检测必须与之保持一致。
    let stdout = run_lark_quick(&["whoami", "--as", "user"])?;
    let json_str = extract_json(&stdout);
    let resp: crate::models::WhoamiResponse =
        serde_json::from_str(json_str).map_err(|e| AppError::JsonParse(e.to_string()))?;

    let identity = resp.identity.unwrap_or_default();
    let token_status = resp.token_status.unwrap_or_default();
    let user_name = resp.on_behalf_of.and_then(|o| o.user_name);

    Ok((identity, token_status, user_name))
}

/// 执行 `lark-cli config show`
///
/// 返回 (app_id, brand)，如果未配置返回 None
pub fn config_show() -> AppResult<Option<(String, String)>> {
    let stdout = run_lark_quick(&["config", "show"])?;
    let json_str = extract_json(&stdout);
    let resp: crate::models::ConfigResponse =
        serde_json::from_str(json_str).map_err(|e| AppError::JsonParse(e.to_string()))?;

    Ok(resp
        .app_id
        .map(|app_id| (app_id, resp.brand.unwrap_or_default())))
}

// ============================================================================
// 授权范围巡检（auth check）
// ============================================================================

/// 画板源码：画板本质是「源码 + 渲染」（与思维导图同理），预览图只是渲染结果，
/// 源码才能复用/再编辑。`whiteboard +export --output-type source` 返回原始源码与语法类型。
#[derive(Debug, Clone)]
pub struct WhiteboardSource {
    /// 原始源码（mermaid / plantuml 文本）
    pub code: String,
    /// 语法类型：mermaid / plantuml
    pub syntax_type: String,
}

/// 画板源码对应的文件扩展名：mermaid→.mmd、plantuml→.puml，未知类型退化 .txt。
pub fn whiteboard_source_extension(syntax_type: &str) -> &'static str {
    match syntax_type.to_ascii_lowercase().as_str() {
        "mermaid" => "mmd",
        "plantuml" | "puml" => "puml",
        _ => "txt",
    }
}

/// 取画板源码（`whiteboard +export --output-type source`）
///
/// 与 `whiteboard_export_controlled` 互补：预览图给「用户端看到的样子」，源码给
/// 「可复用/再编辑的结构」。不指定 `--output` 时 lark-cli 直接把源码放进 JSON 的
/// `data.code`，一次调用即可拿到全部内容。
pub fn whiteboard_export_source_controlled(
    whiteboard_token: &str,
    cancelled: Option<&AtomicBool>,
) -> AppResult<WhiteboardSource> {
    let stdout = run_lark_in(
        &[
            "whiteboard",
            "+export",
            "--whiteboard-token",
            whiteboard_token,
            "--output-type",
            "source",
            "--as",
            "user",
        ],
        Duration::from_secs(120),
        cancelled,
        None,
    )?;
    let resp: LarkResponse = serde_json::from_str(extract_json(&stdout))
        .map_err(|e| AppError::JsonParse(e.to_string()))?;
    let data = resp
        .data
        .ok_or_else(|| AppError::LarkCliResponse("响应中缺少 data 字段".to_string()))?;
    let code = data
        .get("code")
        .and_then(|v| v.as_str())
        .ok_or_else(|| AppError::LarkCliResponse("画板源码响应缺少 code 字段".to_string()))?
        .to_string();
    let syntax_type = data
        .get("syntax_type")
        .and_then(|v| v.as_str())
        .unwrap_or("mermaid")
        .to_ascii_lowercase();
    Ok(WhiteboardSource { code, syntax_type })
}

/// 取画板预览图（`whiteboard +export --output-type preview`）
///
/// 画板（白板）有两种形态，都靠这一条命令出图：
/// - 文档内嵌 `<whiteboard token="…"/>` 块：token 来自 `docs +fetch` 的正文标签；
/// - Wiki 里的独立画板节点：`obj_token` 就是 whiteboard token。
///
/// 命令自带「按实际 Content-Type 补扩展名」行为，所以 `output_path` 传不带扩展名的
/// 基名、拿返回值里的真实路径用。
pub fn whiteboard_export_controlled(
    whiteboard_token: &str,
    output_path: &str,
    cancelled: Option<&AtomicBool>,
) -> AppResult<String> {
    let stdout = run_lark_in(
        &[
            "whiteboard",
            "+export",
            "--whiteboard-token",
            whiteboard_token,
            "--output-type",
            "preview",
            "--output",
            output_path,
            "--overwrite",
            "--as",
            "user",
        ],
        Duration::from_secs(120),
        cancelled,
        write_dir_of(output_path).as_deref(),
    )?;
    let resp: LarkResponse = serde_json::from_str(extract_json(&stdout))
        .map_err(|e| AppError::JsonParse(e.to_string()))?;
    let data = resp
        .data
        .ok_or_else(|| AppError::LarkCliResponse("响应中缺少 data 字段".to_string()))?;
    Ok(data
        .get("preview_image_path")
        .or_else(|| data.get("output_path"))
        .and_then(|value| value.as_str())
        .unwrap_or(output_path)
        .to_string())
}

/// `LOGIN_SCOPES` 的数组形式（常量字符串仍是唯一来源）
pub fn required_scopes() -> Vec<String> {
    LOGIN_SCOPES
        .split_whitespace()
        .map(str::to_string)
        .collect()
}

/// 巡检当前 token 是否具备全部必需 scope。
///
/// 执行 `lark-cli auth check --scope <LOGIN_SCOPES> --json`——这是 lark-cli 专门用来
/// 「查当前 token 有没有这些 scope」的入口，不发业务请求、不改任何状态。
///
/// 与业务命令的关系：业务命令失败后用户只能看到一句 `user lacks permission ...`，
/// 巡检把这件事提前到体检阶段，并给出可执行的修复入口（清除登录态并重新登录）。
/// 任何执行/解析层面的意外都降级为 `unknown`——授权巡检本身不该把用户挡在功能外面。
pub fn check_scopes() -> ScopeCheck {
    let required = required_scopes();
    if !lark_cli_exists() {
        return ScopeCheck::skipped("lark-cli 未安装，跳过授权范围检查");
    }
    let scope_arg = required.join(" ");
    let raw = match run_lark_raw_in(
        &["auth", "check", "--scope", &scope_arg, "--json"],
        Duration::from_secs(20),
        None,
        None,
    ) {
        Ok(raw) => raw,
        Err(error) => return ScopeCheck::unknown(required, format!("授权范围检查失败：{error}")),
    };
    // 失败时 lark-cli 可能把 JSON 打到 stderr（stdout 空）
    let text = if raw.stdout.trim().is_empty() {
        raw.stderr.as_str()
    } else {
        raw.stdout.as_str()
    };
    parse_scope_check(text, &required)
}

/// CLI 将权限查询标为条件授权。仅缺这一项时仍可尝试下载，不拦截其他导出。
fn scope_gaps(required: &[String], granted: Vec<String>, missing: Vec<String>) -> ScopeCheck {
    if missing.as_slice() == [MEDIA_AUTH_SCOPE] {
        return ScopeCheck {
            state: "limited".into(),
            required: required.to_vec(),
            granted,
            missing,
            message: format!(
                "尚未授权查询音视频下载权限（{MEDIA_AUTH_SCOPE}）。可继续下载。若内嵌音视频失败，请在「飞书终端」重新授权。"
            ),
        };
    }
    let message = format!(
        "缺少 {} 项授权：{}。请先确认飞书应用已开通这些权限，再到「飞书终端」清除登录态并重新登录。",
        missing.len(),
        missing.join("、")
    );
    ScopeCheck::missing(required.to_vec(), granted, missing, message)
}

/// 解析 `auth check --json` 的输出。
///
/// **保守判定**：只有拿到确切的缺项证据（已授予清单逐项比对、或响应里直接给缺项清单）
/// 才返回 `missing`；其余无法判定的一律 `unknown`，不阻断导出。
/// 1.0.93 成功响应的字段名无法离线确证，所以把几种常见命名都兜住。
fn parse_scope_check(text: &str, required: &[String]) -> ScopeCheck {
    let clean = strip_ansi(text);
    let json_str = extract_json(&clean);
    let value: serde_json::Value = match serde_json::from_str(json_str) {
        Ok(value) => value,
        Err(error) => {
            return ScopeCheck::unknown(
                required.to_vec(),
                format!("无法解析权限检查结果（{error}）"),
            )
        }
    };

    let error = value.get("error");

    // **未登录必须先分流**：实测 `auth check` 在无令牌时返回
    // `{"error": "not_logged_in", "missing": [<全部申请项>], "ok": false}` ——
    // 这里的 missing 是"根本没有令牌"的连带结果，不是"令牌缺权限"。
    // 若照字面判成 missing，未登录会被当成"缺 14 项权限"拦下导出，文案完全指错方向。
    let error_code = error
        .and_then(|e| {
            e.as_str()
                .map(str::to_string)
                .or_else(|| {
                    e.get("subtype")
                        .and_then(|v| v.as_str())
                        .map(str::to_string)
                })
                .or_else(|| e.get("type").and_then(|v| v.as_str()).map(str::to_string))
        })
        .unwrap_or_default();
    if matches!(
        error_code.as_str(),
        "not_logged_in"
            | "token_missing"
            | "token_expired"
            | "need_user_authorization"
            | "authentication"
    ) {
        return ScopeCheck::skipped("未登录或登录已过期，暂不检查授权范围");
    }

    let granted = json_string_array(
        &value,
        &[
            "granted",
            "granted_scopes",
            "grantedScopes",
            "scopes_granted",
        ],
    )
    .filter(|list| !list.is_empty())
    .or_else(|| {
        value.get("data").and_then(|data| {
            json_string_array(data, &["granted", "granted_scopes", "scopes_granted"])
                .filter(|list| !list.is_empty())
        })
    });

    let missing_explicit = error
        .and_then(|e| json_string_array(e, &["missing_scopes", "missingScopes", "missing"]))
        .filter(|list| !list.is_empty())
        .or_else(|| {
            json_string_array(&value, &["missing", "missing_scopes", "missingScopes"])
                .filter(|list| !list.is_empty())
        });

    // 1) 有已授予清单：逐项比对（最可靠）
    if let Some(granted) = granted {
        let missing: Vec<String> = required
            .iter()
            .filter(|scope| !granted.contains(*scope))
            .cloned()
            .collect();
        if missing.is_empty() {
            return ScopeCheck::ok(
                required.to_vec(),
                granted.clone(),
                format!(
                    "已授权 {} 项，覆盖全部 {} 项必需权限",
                    granted.len(),
                    required.len()
                ),
            );
        }
        return scope_gaps(required, granted, missing);
    }

    // 2) 响应里直接给了缺项清单
    if let Some(missing) = missing_explicit {
        return scope_gaps(required, Vec::new(), missing);
    }

    // 3) 命令自报通过：认为必需 scope 齐全
    if value.get("ok").and_then(|v| v.as_bool()).unwrap_or(false) {
        return ScopeCheck::ok(
            required.to_vec(),
            Vec::new(),
            format!("权限检查通过（{} 项必需权限齐全）", required.len()),
        );
    }

    // 4) 其余降级为 unknown，并尽量带上命令自己的解释
    let detail = error
        .and_then(|e| e.get("message"))
        .and_then(|v| v.as_str())
        .map(str::to_string)
        .unwrap_or_else(|| clean.trim().chars().take(200).collect::<String>());
    let detail = detail.trim();
    ScopeCheck::unknown(
        required.to_vec(),
        if detail.is_empty() {
            "授权范围检查未返回可用结果".to_string()
        } else {
            format!("无法确认授权范围：{}", translate_error_message(detail))
        },
    )
}

/// 从 JSON 对象里按候选键名取字符串数组（数组为空视作没有）
fn json_string_array(value: &serde_json::Value, keys: &[&str]) -> Option<Vec<String>> {
    for key in keys {
        if let Some(array) = value.get(*key).and_then(|v| v.as_array()) {
            return Some(
                array
                    .iter()
                    .filter_map(|v| v.as_str().map(str::to_string))
                    .collect(),
            );
        }
    }
    None
}

/// 去掉 ANSI 颜色转义（部分终端下 lark-cli 会给 JSON 上色）
fn strip_ansi(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            // ESC [ ... <字母>：整段控制序列丢弃
            if chars.peek() == Some(&'[') {
                chars.next();
                for c in chars.by_ref() {
                    if c.is_ascii_alphabetic() {
                        break;
                    }
                }
            }
            continue;
        }
        out.push(c);
    }
    out
}

/// 后台流式执行 `config init --new`（阻塞式浏览器创建向导）。
///
/// 这是创建飞书应用的**唯一**入口：同步阻塞版会占住调用方最长 600 秒且拿不到
/// 向导 URL，已移除。本函数把每一行 stdout/stderr 实时交给 `on_line`，
/// 供调用方在向导阻塞期间提取验证 URL 并持续更新进度。命令最长运行 600 秒，
/// 超时/异常退出均返回 Err，正常退出返回最后一行 stdout（去空行）。
pub fn config_init_stream(
    brand: &str,
    lang: &str,
    on_line: Arc<dyn Fn(&str) + Send + Sync>,
) -> AppResult<String> {
    let args = [
        "config".to_string(),
        "init".to_string(),
        "--new".to_string(),
        "--brand".to_string(),
        brand.to_string(),
        "--lang".to_string(),
        lang.to_string(),
    ];
    let mut command = build_command();
    let mut child = command
        .args(&args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| AppError::LarkCliNotFound(e.to_string()))?;
    let stdout_pipe = child
        .stdout
        .take()
        .ok_or_else(|| AppError::Other("无法读取 lark-cli stdout".to_string()))?;
    let stderr_pipe = child
        .stderr
        .take()
        .ok_or_else(|| AppError::Other("无法读取 lark-cli stderr".to_string()))?;

    let cb_out = on_line.clone();
    let out_reader = std::thread::spawn(move || {
        let reader = BufReader::new(stdout_pipe);
        let mut last = String::new();
        for line in reader.lines() {
            let Ok(line) = line else { break };
            cb_out(&line);
            if !line.trim().is_empty() {
                last = line;
            }
        }
        last
    });
    let cb_err = on_line.clone();
    let err_reader = std::thread::spawn(move || {
        let reader = BufReader::new(stderr_pipe);
        let mut last = String::new();
        for line in reader.lines() {
            let Ok(line) = line else { break };
            cb_err(&line);
            if !line.trim().is_empty() {
                last = line;
            }
        }
        last
    });

    const TIMEOUT_SECS: u64 = 600;
    let started = Instant::now();
    let status: ExitStatus = loop {
        if let Some(status) = child
            .wait_timeout(Duration::from_millis(200))
            .map_err(AppError::Io)?
        {
            break status;
        }
        if started.elapsed() >= Duration::from_secs(TIMEOUT_SECS) {
            kill_process_tree(&mut child);
            let _ = child.wait();
            let _ = out_reader.join();
            let _ = err_reader.join();
            return Err(AppError::CommandTimeout(TIMEOUT_SECS));
        }
    };
    let out_last = out_reader
        .join()
        .map_err(|_| AppError::Other("读取 stdout 的线程异常退出".to_string()))?;
    let err_last = err_reader
        .join()
        .map_err(|_| AppError::Other("读取 stderr 的线程异常退出".to_string()))?;

    if status.success() {
        Ok(out_last)
    } else {
        let msg = if !err_last.trim().is_empty() {
            err_last
        } else {
            out_last
        };
        Err(AppError::LarkCliError(msg.trim().to_string()))
    }
}

/// 登录时申请的权限。仅文档素材的导出资格检查是条件权限。
///
/// 注意不要改回 `--domain docs/drive/wiki`：domain 是"大类目"，会捆绑申请
/// 95+ 个权限（大量写入类），实测 lark-cli 1.0.93 的 `--recommend` 几乎不起
/// 作用（101→95）。显式 `--scope` 才是精确申请（docs/LOGIN_ISSUE_20260905.md §3.1）。
///
/// 注意：显式申请≠最终授权范围。token 实际 scope 由开放平台应用后台已开通的
/// 权限点决定（向导创建的应用会把预置权限包一并授予，实测 14 申请 → 110+ 授权）。
/// 文档音视频：CLI 1.0.93 的 docs +media-download 会先调用 permission.members.auth
/// 查询当前身份能否 export，再下载素材。查询权限本身不授予文件的导出权。
///
/// `docs:document:export`（2026-10-08 补）：`sheets +workbook-export` 内部走飞书
/// 「创建导出任务」API（`POST /open-apis/drive/v1/export_tasks`，可用
/// `sheets +workbook-export --dry-run` 看到），该接口的「权限要求」是
/// **导出云文档**——`docs:document:export` 与 `drive:export:readonly` 二者任选其一。
/// `sheets:spreadsheet:read` 只够读表格结构与数据，**不能**替代导出权限。
/// 本清单此前只有 sheets 那条、唯独缺导出权限，导致表格导出对未额外开通该权限
/// 的应用必然失败（报 `user lacks permission for the requested resource`）。
///
/// 取 `docs:document:export` 而非等价项，依据是本机实测：`lark-cli auth check` 显示
/// 作者本机 token `granted: [docs:document:export]` 而缺 `drive:export:readonly`，
/// 同一台机器上表格导出可用——它才是本项目已验证可行的那一项。
///
/// `board:whiteboard:node:read`（2026-11-13 补）：`whiteboard +export --output-type
/// preview` 走 board 服务的 `download_as_image`，只读权限即可（本机 token 已授权该
/// 权限点，但授权清单此前没有它——由「只多不少」原则补上）。
pub const LOGIN_SCOPES: &str = "docx:document:readonly docs:document.content:read \
     docs:document.media:download docs:permission.member:auth docs:document:export \
     drive:file:download drive:drive.metadata:readonly \
     wiki:node:read wiki:node:retrieve wiki:space:retrieve \
     sheets:spreadsheet:read base:app:read base:table:read base:record:read base:field:read \
     board:whiteboard:node:read";

const MEDIA_AUTH_SCOPE: &str = "docs:permission.member:auth";

/// 执行 `lark-cli auth login --scope <LOGIN_SCOPES>`（阻塞模式）
pub fn auth_login_blocking() -> AppResult<String> {
    run_lark_interactive(&["auth", "login", "--scope", LOGIN_SCOPES])
}

/// 执行 `lark-cli auth login --scope <LOGIN_SCOPES> --no-wait --json`（非阻塞模式）
pub fn auth_login_no_wait() -> AppResult<String> {
    run_lark(&[
        "auth",
        "login",
        "--scope",
        LOGIN_SCOPES,
        "--no-wait",
        "--json",
    ])
}

/// 执行 `lark-cli auth login --device-code <code>`
///
/// lark-cli 自述最长阻塞约 10 分钟等待用户在浏览器完成授权；
/// 超时上限 620s 略大于 lark-cli 内部上限，避免恰好临界误杀。
/// 注意：该命令不可并发/重启执行——lark-cli 每次重启会作废上一轮的 device code。
pub fn auth_login_with_device_code(device_code: &str) -> AppResult<String> {
    run_lark_with_timeout(
        &["auth", "login", "--device-code", device_code],
        Duration::from_secs(620),
        None,
    )
}

/// 执行 `lark-cli auth logout --json`
///
/// 清除 lark-cli 保存的飞书登录凭据（token）。退出后 whoami / check_env
/// 将返回未登录状态。普通写命令，短超时即可。
pub fn auth_logout() -> AppResult<String> {
    run_lark(&["auth", "logout", "--json"])
}

/// 执行 `lark-cli docs +fetch --doc <url> --doc-format markdown --as user`
///
/// 对应 Python: fetch_doc(node_token)
/// 只取正文，不取 `reference_map`
pub fn docs_fetch(url: &str) -> AppResult<String> {
    docs_fetch_controlled(url, None)
}

pub fn docs_fetch_controlled(url: &str, cancelled: Option<&AtomicBool>) -> AppResult<String> {
    Ok(docs_fetch_with_refs_controlled(url, cancelled)?.content)
}

/// 一次 `docs +fetch` 的结果
#[derive(Debug, Clone)]
pub struct DocsFetch {
    /// 正文（当前实现为 Markdown）
    pub content: String,
    /// 富对象引用表：内嵌 HTML 内容块的正文只在这里，正文里只剩一个 `data-ref`
    pub reference_map: serde_json::Value,
}

impl DocsFetch {
    /// 取一个内嵌 HTML 内容块的正文（`<html5-block data-ref="html5_1"/>`）
    ///
    /// 服务端把正文放在 `reference_map["html5-block"][data_ref]["data"]`。
    /// 取不到就返回 `None`，由调用方保持原文并提示，**不假装成功**。
    pub fn html5_block(&self, data_ref: &str) -> Option<&str> {
        self.reference_map
            .get("html5-block")?
            .get(data_ref)?
            .get("data")?
            .as_str()
    }
}

/// 取正文 + `reference_map`（内嵌 HTML 内容块的正文挂在里面）
pub fn docs_fetch_with_refs_controlled(
    url: &str,
    cancelled: Option<&AtomicBool>,
) -> AppResult<DocsFetch> {
    fetch_document_controlled(url, "markdown", cancelled)
}

/// 取 DocxXML 形态的正文
///
/// 只有需要"Markdown 表达不了的信息"时才用（例如 h7~h9 的真实层级——
/// Markdown 一律塌成 `######`，从 Markdown 里分不出来）。
pub fn docs_fetch_xml_controlled(url: &str, cancelled: Option<&AtomicBool>) -> AppResult<String> {
    Ok(fetch_document_controlled(url, "xml", cancelled)?.content)
}

fn fetch_document_controlled(
    url: &str,
    doc_format: &str,
    cancelled: Option<&AtomicBool>,
) -> AppResult<DocsFetch> {
    let stdout = run_lark_with_timeout(
        &[
            "docs",
            "+fetch",
            "--doc",
            url,
            "--doc-format",
            doc_format,
            "--as",
            "user",
        ],
        Duration::from_secs(120),
        cancelled,
    )?;
    let resp: LarkResponse = serde_json::from_str(extract_json(&stdout))
        .map_err(|e| AppError::JsonParse(e.to_string()))?;
    let data = resp
        .data
        .ok_or_else(|| AppError::LarkCliResponse("响应中缺少 data 字段".to_string()))?;

    let fetch_data: crate::models::FetchDocData =
        serde_json::from_value(data).map_err(|e| AppError::JsonParse(e.to_string()))?;

    Ok(DocsFetch {
        content: fetch_data.document.content,
        reference_map: fetch_data.document.reference_map,
    })
}

/// 执行 `lark-cli docs +media-preview --token <token> --output <path> --as user`
///
/// 对应 Python: preview_image(token, output_path)
/// 命令参数与 Python 参考代码完全一致：不加 --format json，不加 --overwrite
/// 返回图片保存路径
pub fn docs_media_preview(token: &str, output_path: &str) -> AppResult<String> {
    docs_media_preview_controlled(token, output_path, None)
}

pub fn docs_media_preview_controlled(
    token: &str,
    output_path: &str,
    cancelled: Option<&AtomicBool>,
) -> AppResult<String> {
    docs_media_request(
        "+media-preview",
        token,
        output_path,
        write_dir_of(output_path).as_deref(),
        Duration::from_secs(120),
        cancelled,
    )?
    .saved_path
    .ok_or_else(|| AppError::LarkCliResponse("media-preview 返回中缺少 saved_path".to_string()))
}

/// 获取文档内嵌素材的原始字节。CLI 直接流式写入暂存文件，音视频不经过 stdout。
pub(crate) fn docs_av_download(
    token: &str,
    target: &Path,
    cancelled: Option<&AtomicBool>,
) -> AppResult<crate::models::MediaPreviewData> {
    let filename = target
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| AppError::InvalidInput("无效的音视频暂存路径".into()))?;
    docs_media_request(
        "+media-download",
        token,
        filename,
        target.parent(),
        Duration::from_secs(1800),
        cancelled,
    )
}

fn docs_media_request(
    command: &str,
    token: &str,
    output_path: &str,
    cwd: Option<&Path>,
    timeout: Duration,
    cancelled: Option<&AtomicBool>,
) -> AppResult<crate::models::MediaPreviewData> {
    let stdout = run_lark_in(
        &[
            "docs",
            command,
            "--token",
            token,
            "--output",
            output_path,
            "--as",
            "user",
        ],
        timeout,
        cancelled,
        cwd,
    )?;
    let resp: LarkResponse = serde_json::from_str(extract_json(&stdout))
        .map_err(|e| AppError::JsonParse(e.to_string()))?;
    let data = resp
        .data
        .ok_or_else(|| AppError::LarkCliResponse("响应中缺少 data 字段".to_string()))?;

    serde_json::from_value(data).map_err(|e| AppError::JsonParse(e.to_string()))
}

pub fn sheets_export(url: &str, output_path: &str) -> AppResult<String> {
    sheets_export_controlled(url, output_path, SheetExportMode::Official, None)
}

/// 表格导出模式（对应设置里的"表格导出为纯数据"开关）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SheetExportMode {
    /// 官方导出版式优先：保留原表版式；公式只写公式、不写缓存值，
    /// 被服务端拒绝（1069902 文档级限制）时自动降级为 `PureData`。
    Official,
    /// 纯数据：直接"读单元格 → 本地生成 xlsx"，文件里全部是算好的值，无样式。
    ///
    /// 给需要把文件喂给脚本 / 其他系统的用户用——那些工具不会执行公式。
    PureData,
}

/// 导出电子表格：先走官方「导出任务」接口，被拒时降级为"读单元格 + 本地生成 xlsx"。
///
/// 为什么要降级（2026-10-09 实测）：导出任务接口（`POST /open-apis/drive/v1/export_tasks`）
/// 除了应用授权，还要求**文档本身允许导出/下载**。只读协作者拿到的是
/// `1069902 permission_denied`——而"只能读、但不能导出"恰恰是本工具最典型的用户场景。
/// 实测同一条文档：`+workbook-info` / `+csv-get` 这类**读接口**在只读身份下完全可用，
/// 所以被拒时改用读接口取数据、本地拼 xlsx，做到"只读文档也能导出"。
///
/// 取舍：降级产物只有**值**（公式以计算结果落盘），没有原表格的样式/合并/图表；
/// 官方导出能成功时永远优先官方导出——除非调用方显式要求 `PureData`。
pub fn sheets_export_controlled(
    url: &str,
    output_path: &str,
    mode: SheetExportMode,
    cancelled: Option<&AtomicBool>,
) -> AppResult<String> {
    // 「纯数据」是用户显式选择：跳过官方导出版式，直接读值，避免公式格在
    // 不执行公式的程序里显示为空。
    if mode == SheetExportMode::PureData {
        crate::logger::info(format!("按设置导出纯数据（读单元格生成 xlsx）：{url}"));
        return sheets_export_via_read_api(url, output_path);
    }
    match sheets_export_via_task_api(url, output_path, cancelled) {
        Ok(saved) => Ok(saved),
        Err(error) if is_export_permission_denied(&error) => {
            crate::logger::info(format!(
                "导出任务接口被拒（{error}），降级为读单元格生成 xlsx：{url}"
            ));
            sheets_export_via_read_api(url, output_path)
        }
        Err(error) => Err(error),
    }
}

/// 官方导出任务接口（`sheets +workbook-export`）
fn sheets_export_via_task_api(
    url: &str,
    output_path: &str,
    cancelled: Option<&AtomicBool>,
) -> AppResult<String> {
    let stdout = run_lark_in(
        &[
            "sheets",
            "+workbook-export",
            "--url",
            url,
            "--file-extension",
            "xlsx",
            "--output-path",
            output_path,
            "--as",
            "user",
        ],
        Duration::from_secs(120),
        cancelled,
        write_dir_of(output_path).as_deref(),
    )?;
    let resp: LarkResponse = serde_json::from_str(extract_json(&stdout))
        .map_err(|e| AppError::JsonParse(e.to_string()))?;
    let data = resp
        .data
        .ok_or_else(|| AppError::LarkCliResponse("响应中缺少 data 字段".to_string()))?;
    Ok(data
        .get("saved_path")
        .or_else(|| data.get("output_path"))
        .and_then(|value| value.as_str())
        .unwrap_or(output_path)
        .to_string())
}

/// 是否为"文档级不让导出"类错误（服务端 1069902 / 权限被拒）。
///
/// 只有这一类才降级：网络故障、限频、token 过期等应当原样报错，
/// 不能因为读接口恰好还能用就把真实问题藏起来。
fn is_export_permission_denied(error: &AppError) -> bool {
    let text = error.to_string();
    text.contains("1069902")
        || text.contains("lacks permission")
        || text.contains("permission_denied")
        || text.contains("不允许导出")
}

/// 降级导出：`+workbook-info` 取子表清单 → 每个子表 `+csv-get` 取数据 → 本地写 xlsx。
fn sheets_export_via_read_api(url: &str, output_path: &str) -> AppResult<String> {
    let (title, sheets) = sheets_workbook_info(url)?;
    if sheets.is_empty() {
        return Err(AppError::LarkCliResponse(format!(
            "表格「{title}」没有可读取的子表"
        )));
    }

    let mut book = rust_xlsxwriter::Workbook::new();
    for (sheet_id, sheet_name, rows, cols) in &sheets {
        let csv_text = sheets_csv_for_sheet(url, sheet_id, *rows, *cols)?;
        let worksheet = book.add_worksheet();
        let name = sanitize_sheet_name(sheet_name);
        worksheet
            .set_name(name)
            .map_err(|e| AppError::Other(format!("设置工作表名失败: {e}")))?;

        let mut reader = csv::ReaderBuilder::new()
            .has_headers(false)
            .flexible(true)
            .from_reader(csv_text.as_bytes());
        for (row, record) in reader.records().enumerate() {
            let record = record.map_err(|e| AppError::Other(format!("解析 CSV 失败: {e}")))?;
            for (col, field) in record.iter().enumerate() {
                if field.is_empty() {
                    continue;
                }
                // 只在"完全可逆"时才写成数字：`001` / `1.50` / `A001` 一律保持文本，
                // 否则 Excel 会把它们变成 1 / 1.5 / 报错，等于改数据。
                match parse_exact_number(field) {
                    Some(number) => worksheet.write_number(row as u32, col as u16, number),
                    None => worksheet.write_string(row as u32, col as u16, field),
                }
                .map_err(|e| AppError::Other(format!("写入单元格失败: {e}")))?;
            }
        }
    }

    book.save(output_path)
        .map_err(|e| AppError::Other(format!("写出 xlsx 失败: {e}")))?;
    Ok(output_path.to_string())
}

/// xlsx 工作表名限制：≤31 字符，且不能含 `[ ] : * ? / \`。
fn sanitize_sheet_name(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .map(|c| {
            if matches!(c, '[' | ']' | ':' | '*' | '?' | '/' | '\\') {
                '_'
            } else {
                c
            }
        })
        .take(31)
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        "Sheet".to_string()
    } else {
        trimmed.to_string()
    }
}

/// 电子表格结构：`(标题, [(sheet_id, sheet_name, row_count, column_count)])`。
type SheetsWorkbookInfo = (String, Vec<(String, String, u32, u32)>);

/// 读电子表格结构。
fn sheets_workbook_info(url: &str) -> AppResult<SheetsWorkbookInfo> {
    let stdout = run_lark(&[
        "sheets",
        "+workbook-info",
        "--url",
        url,
        "--as",
        "user",
        "--format",
        "json",
    ])?;
    let resp: LarkResponse = serde_json::from_str(extract_json(&stdout))
        .map_err(|e| AppError::JsonParse(e.to_string()))?;
    let data = resp
        .data
        .ok_or_else(|| AppError::LarkCliResponse("响应中缺少 data 字段".to_string()))?;

    let title = data
        .get("title")
        .and_then(|v| v.as_str())
        .unwrap_or_default()
        .to_string();
    let sheets = data
        .get("sheets")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|item| {
                    let id = item.get("sheet_id").and_then(|v| v.as_str())?;
                    let name = item
                        .get("sheet_name")
                        .and_then(|v| v.as_str())
                        .unwrap_or(id);
                    // 行列数用于分块读取：绝不能靠"一次读完整表"，
                    // csv-get 有字符上限，超了只会截断（has_more），会静默丢数据。
                    let rows = item.get("row_count").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
                    let cols = item
                        .get("column_count")
                        .and_then(|v| v.as_u64())
                        .unwrap_or(0) as u32;
                    Some((id.to_string(), name.to_string(), rows, cols))
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    Ok((title, sheets))
}

/// 读单个子表的全部数据（**分块**，可覆盖大表）。
///
/// 为什么不一次读完：`+csv-get` 有**字符上限**（默认 50 万，超了只会截断并置 `has_more`）——
/// 一次性读大表会**静默丢数据**。这里按行分块（每块 1000 行）+ 逐块校验 `has_more`，
/// 任一块仍被截断就**直接报错**，绝不产出"看起来成功"的残缺文件。
fn sheets_csv_for_sheet(url: &str, sheet_id: &str, rows: u32, cols: u32) -> AppResult<String> {
    const CHUNK_ROWS: u32 = 1000;
    let last_col = column_letter(cols);
    let total_rows = rows.max(1);
    let mut out = String::new();
    let mut start = 1u32;

    while start <= total_rows {
        let end = (start + CHUNK_ROWS - 1).min(total_rows);
        let range = format!("A{start}:{last_col}{end}");
        let (chunk, has_more, warning) = csv_get_chunk(url, sheet_id, &range)?;
        if let Some(warning) = warning {
            crate::logger::info(format!("csv-get 警告（{range}）：{warning}"));
        }
        if has_more {
            return Err(AppError::LarkCliResponse(format!(
                "读取表格数据时被截断（区间 {range}）：该区间单元格内容过大，\
                 已中止以免产出不完整文件。请缩小该子表规模或改用官方导出。"
            )));
        }
        out.push_str(&chunk);
        if !chunk.is_empty() && !chunk.ends_with('\n') {
            out.push('\n');
        }
        start = end + 1;
    }
    Ok(out)
}

/// 一个子表的读取结果（数据 + 图片格位置）
pub struct SheetCsv {
    pub sheet_id: String,
    pub name: String,
    /// 该子表的 CSV 文本（含表内全部行，空行也在）
    pub csv: String,
    /// 含内嵌图片的格子：`(真实行号 1-based, 列下标 0-based)`
    pub image_cells: Vec<(u32, usize)>,
    /// `image_cells` 是否完整（读取被截断、或行号无法对齐时为 `false`）
    pub image_cells_complete: bool,
}

/// 读整张电子表格：返回 `(标题, 各子表读取结果)`
///
/// 给"文档内嵌电子表格"用（见 `markdown::find_rich_refs`）：内嵌表只有 token，
/// 正文里没有内容，必须按 token 读回来。复用已有的分块读取路径，因此大表同样
/// 不会被 `csv-get` 的字符上限静默截断。
pub fn sheets_read_all_csv(url: &str) -> AppResult<(String, Vec<SheetCsv>)> {
    let (title, sheets) = sheets_workbook_info(url)?;
    let mut out = Vec::with_capacity(sheets.len());
    for (sheet_id, sheet_name, rows, cols) in &sheets {
        let csv_text = sheets_csv_for_sheet(url, sheet_id, *rows, *cols)?;

        // 图片位置是"锦上添花"：读失败/读不全都不该让整张表读不出来，
        // 只把 `complete` 置 false，正文里照实说明"位置未读全"。
        let (mut image_cells, mut complete) = match sheets_image_cells(url, sheet_id, *rows, *cols)
        {
            Ok(result) => result,
            Err(error) => {
                crate::logger::warn(format!(
                    "读取子表 {sheet_id} 的内嵌图片位置失败（不影响数据读取）：{error}"
                ));
                (Vec::new(), false)
            }
        };

        // 图片位置靠"CSV 第 i 行 = 真实第 i 行"对齐；一旦对不上（单元格内含换行等）
        // 就让标记整体失效——标错格子比不标更糟。
        if !image_cells.is_empty() && csv_text.lines().count() != *rows as usize {
            crate::logger::warn(format!(
                "子表 {sheet_id} 的 CSV 行数（{}）与表行数（{rows}）不一致，跳过图片位置标记",
                csv_text.lines().count()
            ));
            image_cells.clear();
            complete = false;
        }

        out.push(SheetCsv {
            sheet_id: sheet_id.clone(),
            name: sheet_name.clone(),
            csv: csv_text,
            image_cells,
            image_cells_complete: complete,
        });
    }
    Ok((title, out))
}

/// 找出一个子表里含**非文本嵌入内容**（图片）的格子位置
///
/// 为什么不能只靠 `+csv-get`：CSV 只能表达文本，图片格在 CSV 里就是空串，
/// 内联到正文后那格看着像"原表本来就是空的"。这里用 `+cells-get --include value`
/// 拿 `rich_text`，其中 `type == "embed-image"` 的段就是内嵌图片。
///
/// 返回 `(位置, 是否完整)`；`has_more` 为真说明这次读被截断，位置可能不全。
fn sheets_image_cells(
    url: &str,
    sheet_id: &str,
    rows: u32,
    cols: u32,
) -> AppResult<(Vec<(u32, usize)>, bool)> {
    if rows == 0 || cols == 0 {
        return Ok((Vec::new(), true));
    }
    let range = format!("A1:{}{}", column_letter(cols), rows);
    let stdout = run_lark(&[
        "sheets",
        "+cells-get",
        "--url",
        url,
        "--sheet-id",
        sheet_id,
        "--range",
        &range,
        "--include",
        "value",
        "--max-chars",
        "5000000",
        "--as",
        "user",
        "--format",
        "json",
    ])?;
    let resp: LarkResponse = serde_json::from_str(extract_json(&stdout))
        .map_err(|e| AppError::JsonParse(e.to_string()))?;
    let data = resp
        .data
        .ok_or_else(|| AppError::LarkCliResponse("响应中缺少 data 字段".to_string()))?;
    let complete = !data
        .get("has_more")
        .and_then(|value| value.as_bool())
        .unwrap_or(false);

    let mut out = Vec::new();
    let Some(ranges) = data.get("ranges").and_then(|value| value.as_array()) else {
        return Ok((out, complete));
    };
    for range in ranges {
        let row_indices: Vec<u32> = range
            .get("row_indices")
            .and_then(|value| value.as_array())
            .map(|items| {
                items
                    .iter()
                    .filter_map(|item| item.as_u64().map(|n| n as u32))
                    .collect()
            })
            .unwrap_or_default();
        let col_indices: Vec<usize> = range
            .get("col_indices")
            .and_then(|value| value.as_array())
            .map(|items| {
                items
                    .iter()
                    .enumerate()
                    .map(|(fallback, item)| {
                        item.as_str().and_then(column_index).unwrap_or(fallback)
                    })
                    .collect()
            })
            .unwrap_or_default();
        let Some(cells) = range.get("cells").and_then(|value| value.as_array()) else {
            continue;
        };
        // 行列索引与二维数组必须一一对应，对不上就整段跳过，避免标错位置
        let first_row_len = cells
            .first()
            .and_then(|row| row.as_array())
            .map(|row| row.len())
            .unwrap_or(0);
        if row_indices.len() != cells.len() || col_indices.len() != first_row_len {
            continue;
        }
        for (row_offset, row) in cells.iter().enumerate() {
            let Some(cells_in_row) = row.as_array() else {
                continue;
            };
            for (col_offset, cell) in cells_in_row.iter().enumerate() {
                let has_embedded_image = cell
                    .get("rich_text")
                    .and_then(|value| value.as_array())
                    .map(|segments| {
                        segments.iter().any(|segment| {
                            segment.get("type").and_then(|value| value.as_str())
                                == Some("embed-image")
                        })
                    })
                    .unwrap_or(false);
                if has_embedded_image {
                    out.push((row_indices[row_offset], col_indices[col_offset]));
                }
            }
        }
    }
    Ok((out, complete))
}

/// 列名 → 下标（`A` → 0、`AA` → 26）
fn column_index(letters: &str) -> Option<usize> {
    let letters = letters.trim();
    if letters.is_empty() {
        return None;
    }
    let mut index = 0usize;
    for ch in letters.chars() {
        let upper = ch.to_ascii_uppercase();
        if !upper.is_ascii_uppercase() {
            return None;
        }
        index = index * 26 + (upper as usize - 'A' as usize + 1);
    }
    Some(index - 1)
}

/// 读一个区间，返回 `(CSV 文本, 是否被截断, 警告文案)`。
fn csv_get_chunk(
    url: &str,
    sheet_id: &str,
    range: &str,
) -> AppResult<(String, bool, Option<String>)> {
    let stdout = run_lark(&[
        "sheets",
        "+csv-get",
        "--url",
        url,
        "--sheet-id",
        sheet_id,
        "--range",
        range,
        // 刻意**不传** `--include-row-prefix`：
        // ① 它是布尔 flag，写 `--include-row-prefix false`（两个参数）会被 lark-cli 当成
        //    位置参数直接报错 `positional arguments are not supported (got ["false"])`
        //    ——整条降级路径会全挂（2026-10-09 实测踩到）；
        // ② 写成 `--include-row-prefix=false` 虽能跑通，但 CLI 会**在每行前留一个空格**
        //    当占位（实测 ` 姓名,...`），空行变成 `" "` → 被写进 A 列，且首列值多一个空格。
        // 因此保留默认（带 `[row=N] ` 前缀），由 `strip_row_annotations` 精确剥前缀。
        "--max-chars",
        "5000000",
        "--as",
        "user",
        "--format",
        "json",
    ])?;
    let resp: LarkResponse = serde_json::from_str(extract_json(&stdout))
        .map_err(|e| AppError::JsonParse(e.to_string()))?;
    let data = resp
        .data
        .ok_or_else(|| AppError::LarkCliResponse("响应中缺少 data 字段".to_string()))?;

    let text = data
        .get("csv")
        .and_then(|v| v.as_str())
        .map(str::to_string)
        .or_else(|| {
            data.get("annotated_csv")
                .and_then(|v| v.as_str())
                .map(strip_row_annotations)
        })
        .unwrap_or_default();
    let has_more = data
        .get("has_more")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let warning = data
        .get("warning_message")
        .and_then(|v| v.as_str())
        .filter(|w| !w.trim().is_empty())
        .map(str::to_string);
    Ok((text, has_more, warning))
}

/// 列号 → 列名（1 → A、27 → AA）
fn column_letter(column: u32) -> String {
    let mut out = String::new();
    let mut n = column.max(1);
    while n > 0 {
        let rem = ((n - 1) % 26) as u8;
        out.insert(0, (b'A' + rem) as char);
        n = (n - 1) / 26;
    }
    out
}

/// 只在**完全可逆**时把文本当成数字，避免破坏 `001` / `1.50` / `A001` 这类值。
fn parse_exact_number(field: &str) -> Option<f64> {
    if field.is_empty() || field.trim() != field {
        return None;
    }
    let value: f64 = field.parse().ok()?;
    if !value.is_finite() {
        return None;
    }
    let round_trip = if value.fract() == 0.0 && value.abs() < 1e15 {
        format!("{}", value as i64)
    } else {
        format!("{value}")
    };
    (round_trip == field).then_some(value)
}

/// 去掉 `[row=N] ` 行号前缀
///
/// 仅当方括号内恰为 `row=<数字>` 时才剥（lark-cli 该字段是 `annotated_csv`，
/// 每行前加 `[row=1] `）。写成"见 `[` 就剥"会误伤恰好以方括号开头的单元格内容。
fn strip_row_annotations(text: &str) -> String {
    text.lines()
        .map(|line| {
            line.strip_prefix('[')
                .and_then(|rest| {
                    let close = rest.find("] ")?;
                    let rows = rest[..close].strip_prefix("row=")?;
                    let is_row_number =
                        !rows.is_empty() && rows.chars().all(|c| c.is_ascii_digit());
                    is_row_number.then(|| &rest[close + 2..])
                })
                .unwrap_or(line)
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// 云盘直链不一定属于知识库，直接查源文件标题。
pub(crate) fn drive_title(token: &str, doc_type: &str) -> AppResult<String> {
    let body =
        serde_json::json!({"request_docs":[{"doc_token":token, "doc_type":doc_type}]}).to_string();
    let data = run_lark_get_data(&[
        "drive",
        "metas",
        "batch_query",
        "--data",
        &body,
        "--as",
        "user",
    ])?;
    data["metas"][0]["title"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| AppError::LarkCliResponse("无法读取云盘文件名，请确认链接和访问权限".into()))
}

/// 使用源文件类型，避免把压缩预览或封面当成原件。
pub(crate) fn drive_source(
    token: &str,
    target: &Path,
    cancelled: Option<&AtomicBool>,
) -> AppResult<crate::models::MediaPreviewData> {
    let name = target
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or_else(|| AppError::InvalidInput("文件名无效".into()))?;
    let stdout = run_lark_in(
        &[
            "drive",
            "+preview",
            "--file-token",
            token,
            "--type",
            "source_file",
            "--output",
            name,
            "--as",
            "user",
        ],
        Duration::from_secs(1800),
        cancelled,
        target.parent(),
    )?;
    let resp: LarkResponse = serde_json::from_str(extract_json(&stdout))
        .map_err(|e| AppError::JsonParse(e.to_string()))?;
    let data = resp
        .data
        .ok_or_else(|| AppError::LarkCliResponse("响应中缺少 data 字段".into()))?;
    if data["selected_type"]
        .as_str()
        .is_some_and(|t| t != "source_file")
    {
        return Err(AppError::Extract("云盘未返回原文件".into()));
    }
    let info: crate::models::MediaPreviewData =
        serde_json::from_value(data).map_err(|e| AppError::JsonParse(e.to_string()))?;
    let len = std::fs::metadata(target)?.len();
    if info.size_bytes.is_some_and(|expected| expected != len) {
        return Err(AppError::Extract("云盘原件下载不完整".into()));
    }
    Ok(info)
}

/// 下载挂载在知识库上的独立云盘文件。
///
/// 用于下载挂载在 Wiki 上的普通文件附件（zip/pdf 等，obj_type=file）。
/// 返回本地保存路径。
pub fn drive_file_preview(token: &str, output_path: &str) -> AppResult<String> {
    drive_file_preview_controlled(token, output_path, None)
}

pub fn drive_file_preview_controlled(
    token: &str,
    output_path: &str,
    cancelled: Option<&AtomicBool>,
) -> AppResult<String> {
    let requested = Path::new(output_path);
    let parent = requested
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let tmp = tempfile::Builder::new()
        .prefix(".larkreader-")
        .tempdir_in(parent)?;
    let part = tmp.path().join("source.part");
    let info = drive_source(token, &part, cancelled)?;
    if cancelled.is_some_and(|c| c.load(std::sync::atomic::Ordering::Relaxed)) {
        return Err(AppError::Extract("任务已取消".into()));
    }
    let name = requested
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or_else(|| AppError::InvalidInput("文件名无效".into()))?;
    let name = crate::media::standalone_filename(name, &part, info.content_type.as_deref())?;
    let target = parent.join(name);
    if target.exists() {
        return Err(AppError::Extract("独立文件已存在，未覆盖".into()));
    }
    std::fs::rename(part, &target)?;
    Ok(target.to_string_lossy().into_owned())
}

pub fn base_table_list(base_token: &str) -> AppResult<serde_json::Value> {
    base_table_list_controlled(base_token, None)
}

pub fn base_table_list_controlled(
    base_token: &str,
    cancelled: Option<&AtomicBool>,
) -> AppResult<serde_json::Value> {
    let stdout = run_lark_with_timeout(
        &[
            "base",
            "+table-list",
            "--base-token",
            base_token,
            "--as",
            "user",
        ],
        Duration::from_secs(120),
        cancelled,
    )?;
    let resp: LarkResponse = serde_json::from_str(extract_json(&stdout))
        .map_err(|e| AppError::JsonParse(e.to_string()))?;
    resp.data
        .ok_or_else(|| AppError::LarkCliResponse("响应中缺少 data 字段".to_string()))
}

pub(crate) fn base_attachment(
    base: &str,
    table: &str,
    record: &str,
    token: &str,
    target: &Path,
    cancelled: Option<&AtomicBool>,
) -> AppResult<crate::models::MediaPreviewData> {
    let name = target
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or_else(|| AppError::InvalidInput("附件名无效".into()))?;
    let stdout = run_lark_in(
        &[
            "base",
            "+record-download-attachment",
            "--base-token",
            base,
            "--table-id",
            table,
            "--record-id",
            record,
            "--file-token",
            token,
            "--output",
            name,
            "--as",
            "user",
            "--format",
            "json",
        ],
        Duration::from_secs(1800),
        cancelled,
        target.parent(),
    )?;
    let resp: LarkResponse = serde_json::from_str(extract_json(&stdout))
        .map_err(|e| AppError::JsonParse(e.to_string()))?;
    let data = resp
        .data
        .ok_or_else(|| AppError::LarkCliResponse("缺少表格附件下载结果".into()))?;
    let file = &data["attachments"][0];
    Ok(crate::models::MediaPreviewData {
        saved_path: None,
        content_type: file["content_type"].as_str().map(str::to_owned),
        size_bytes: file["size_bytes"].as_u64(),
    })
}

pub fn base_records_export(
    base_token: &str,
    table_id: &str,
    output_path: &str,
) -> AppResult<String> {
    base_records_export_controlled(base_token, table_id, output_path, None)
}

pub fn base_records_export_controlled(
    base_token: &str,
    table_id: &str,
    output_path: &str,
    cancelled: Option<&AtomicBool>,
) -> AppResult<String> {
    run_lark_in(
        &[
            "base",
            "+record-list",
            "--base-token",
            base_token,
            "--table-id",
            table_id,
            "--format",
            "ndjson",
            "--output",
            output_path,
            "--overwrite",
            "--as",
            "user",
        ],
        Duration::from_secs(120),
        cancelled,
        write_dir_of(output_path).as_deref(),
    )?;
    Ok(output_path.to_string())
}

/// 执行 `lark-cli wiki +node-get --node-token <token> --as user --format json`
///
/// 返回节点详情（space_id、obj_token、has_child 等）
pub fn wiki_node_get(node_token: &str) -> AppResult<crate::models::NodeGetInfo> {
    let data = run_lark_get_data(&[
        "wiki",
        "+node-get",
        "--node-token",
        node_token,
        "--as",
        "user",
        "--format",
        "json",
    ])?;

    serde_json::from_value(data).map_err(|e| AppError::JsonParse(e.to_string()))
}

/// 执行 `lark-cli wiki +node-list --space-id <id> --parent-node-token <token> --page-all --as user --format json`
///
/// 返回子节点列表
pub fn wiki_node_list(
    space_id: &str,
    parent_node_token: &str,
) -> AppResult<Vec<crate::models::NodeListItem>> {
    let data = run_lark_get_data(&[
        "wiki",
        "+node-list",
        "--space-id",
        space_id,
        "--parent-node-token",
        parent_node_token,
        "--page-all",
        "--as",
        "user",
        "--format",
        "json",
    ])?;

    // node-list 返回格式: { "has_more": false, "nodes": [...] }
    if data.is_array() {
        serde_json::from_value(data).map_err(|e| AppError::JsonParse(e.to_string()))
    } else if let Some(items) = data.get("nodes") {
        serde_json::from_value(items.clone()).map_err(|e| AppError::JsonParse(e.to_string()))
    } else if let Some(items) = data.get("items") {
        serde_json::from_value(items.clone()).map_err(|e| AppError::JsonParse(e.to_string()))
    } else if data.is_null() {
        Ok(vec![])
    } else {
        serde_json::from_value(data).map_err(|e| AppError::JsonParse(e.to_string()))
    }
}

/// 执行 `lark-cli wiki +node-list --space-id <id> --page-all --as user --format json`
///
/// 不带 `--parent-node-token`，返回该 space 下的**全部顶层节点**（互为兄弟）。
/// 用于 FullSpace 模式（整库展开）：用户传入的 URL 可能指向一个无子节点的文档，
/// 此时通过 space 级 node-list 获取所有顶层节点，逐个递归即可覆盖整个知识库。
pub fn wiki_space_roots(space_id: &str) -> AppResult<Vec<crate::models::NodeListItem>> {
    let data = run_lark_get_data(&[
        "wiki",
        "+node-list",
        "--space-id",
        space_id,
        "--page-all",
        "--as",
        "user",
        "--format",
        "json",
    ])?;

    if data.is_array() {
        serde_json::from_value(data).map_err(|e| AppError::JsonParse(e.to_string()))
    } else if let Some(items) = data.get("nodes") {
        serde_json::from_value(items.clone()).map_err(|e| AppError::JsonParse(e.to_string()))
    } else if let Some(items) = data.get("items") {
        serde_json::from_value(items.clone()).map_err(|e| AppError::JsonParse(e.to_string()))
    } else if data.is_null() {
        Ok(vec![])
    } else {
        serde_json::from_value(data).map_err(|e| AppError::JsonParse(e.to_string()))
    }
}

/// 执行 `lark-cli --version`
pub fn lark_cli_version() -> AppResult<String> {
    let output = build_command()
        .arg("--version")
        .output()
        .map_err(|e| AppError::LarkCliNotFound(e.to_string()))?;

    if !output.status.success() {
        return Err(AppError::LarkCliError("无法获取 lark-cli 版本".to_string()));
    }

    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

/// 检查 lark-cli 是否可执行
pub fn lark_cli_exists() -> bool {
    build_command()
        .arg("--version")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

#[cfg(test)]
mod url_tests {
    use super::extract_first_url;
    #[test]
    fn extracts_plain_https() {
        assert_eq!(
            extract_first_url("Go to https://open.feishu.cn/app/new"),
            Some("https://open.feishu.cn/app/new".to_string())
        );
    }

    #[test]
    fn strips_ansi_and_trailing_punctuation() {
        assert_eq!(
            extract_first_url("\u{1b}[36mhttps://example.com/a?b=1&c=2\u{1b}[0m，请打开"),
            Some("https://example.com/a?b=1&c=2".to_string())
        );
    }

    #[test]
    fn http_and_uppercase() {
        assert_eq!(
            extract_first_url("HTTP://A.B/x"),
            Some("HTTP://A.B/x".to_string())
        );
    }

    #[test]
    fn none_when_no_link() {
        assert_eq!(extract_first_url("正在等待创建…"), None);
    }

    #[test]
    fn url_after_chinese_text() {
        assert_eq!(
            extract_first_url(
                "请在浏览器中打开以下链接：https://open.feishu.cn/app/create，完成创建"
            ),
            Some("https://open.feishu.cn/app/create".to_string())
        );
    }
}

#[cfg(test)]
mod sheets_fallback_tests {
    use super::*;

    /// 端到端验证「只读文档降级导出」：需要真实网络 + 本机已登录，因此默认 `#[ignore]`。
    ///
    /// 目标文档是 E2E 测试库里的一张**只读**电子表格——导出任务接口对它返回
    /// `1069902`（文档级不允许导出），正是本降级路径要覆盖的场景。
    ///
    /// 手动运行：`cargo test --lib sheets_read_fallback -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn sheets_read_fallback_writes_xlsx() {
        let out = std::env::temp_dir().join("larkreader-fallback-test.xlsx");
        let _ = std::fs::remove_file(&out);

        let saved = sheets_export_controlled(
            "https://qcny2iztd1p8.feishu.cn/wiki/IeqYwAakGisB05kIqJqcEcB5nJe",
            &out.to_string_lossy(),
            SheetExportMode::Official,
            None,
        )
        .expect("只读文档也应当能导出");

        let size = std::fs::metadata(&saved).expect("产物应存在").len();
        assert!(size > 1000, "xlsx 过小，数据可能没写进去：{size} 字节");
        println!("降级导出产物：{saved}（{size} 字节）");
    }

    #[test]
    fn strips_row_annotation_prefix() {
        assert_eq!(
            strip_row_annotations("[row=1] 姓名,部门\n[row=2] 张三,技术部"),
            "姓名,部门\n张三,技术部"
        );
        // 只剥 `[数字] ` 前缀：单元格内容恰好以 `[abc] ` 开头时不能被误伤
        assert_eq!(strip_row_annotations("[abc] x\n[row=2] y"), "[abc] x\ny");
    }

    #[test]
    fn maps_column_numbers_to_letters() {
        assert_eq!(column_letter(1), "A");
        assert_eq!(column_letter(20), "T");
        assert_eq!(column_letter(26), "Z");
        assert_eq!(column_letter(27), "AA");
        assert_eq!(column_letter(0), "A");
    }

    #[test]
    fn only_converts_reversible_numbers() {
        assert_eq!(parse_exact_number("5"), Some(5.0));
        assert_eq!(parse_exact_number("3.25"), Some(3.25));
        assert_eq!(parse_exact_number("-12"), Some(-12.0));
        // 不可逆的一律保持文本，绝不能让 Excel 把数据改掉
        assert_eq!(parse_exact_number("001"), None);
        assert_eq!(parse_exact_number("1.50"), None);
        assert_eq!(parse_exact_number("A001"), None);
        assert_eq!(parse_exact_number("2021-03-01"), None);
        assert_eq!(parse_exact_number(" 5"), None);
        assert_eq!(parse_exact_number("1e5"), None);
        assert_eq!(parse_exact_number(""), None);
    }

    #[test]
    fn sanitizes_sheet_name() {
        assert_eq!(sanitize_sheet_name("Sheet1"), "Sheet1");
        assert_eq!(sanitize_sheet_name("a/b:c*d?e[f]g"), "a_b_c_d_e_f_g");
        assert_eq!(sanitize_sheet_name("   "), "Sheet");
        assert_eq!(sanitize_sheet_name(&"x".repeat(40)).len(), 31);
    }

    #[test]
    fn detects_export_permission_denied() {
        assert!(is_export_permission_denied(&AppError::LarkCliResponse(
            "飞书拒绝了本次请求（错误码 1069902）".to_string()
        )));
        assert!(is_export_permission_denied(&AppError::LarkCliResponse(
            "user lacks permission for the requested resource".to_string()
        )));
        assert!(!is_export_permission_denied(&AppError::LarkCliResponse(
            "请求过于频繁，请稍后再试。".to_string()
        )));
    }
}

#[cfg(test)]
mod scope_tests {
    use super::{parse_scope_check, strip_ansi, whiteboard_source_extension, LOGIN_SCOPES};
    use crate::models::ScopeCheck;

    fn required() -> Vec<String> {
        LOGIN_SCOPES
            .split_whitespace()
            .map(str::to_string)
            .collect()
    }

    #[test]
    fn login_requests_media_download_and_its_permission_check() {
        let required = super::required_scopes();
        for scope in [
            "docs:document.media:download",
            "docs:permission.member:auth",
        ] {
            assert_eq!(required.iter().filter(|s| *s == scope).count(), 1);
        }
        assert!(!required
            .iter()
            .any(|s| s == "drive:drive" || s == "docs:doc"));
    }

    #[test]
    fn older_grant_without_media_check_is_nonblocking() {
        let mut granted = required();
        granted.retain(|s| s != super::MEDIA_AUTH_SCOPE);
        let response =
            serde_json::json!({"ok":false, "granted":granted, "missing":[super::MEDIA_AUTH_SCOPE]});
        for raw in [
            response,
            serde_json::json!({"ok":false, "missing":[super::MEDIA_AUTH_SCOPE]}),
        ] {
            let check = parse_scope_check(&raw.to_string(), &required());
            assert_eq!(check.state, "limited");
            assert_eq!(check.missing, [super::MEDIA_AUTH_SCOPE]);
            assert!(check.message.contains("飞书终端"));
        }
        let raw = serde_json::json!({"ok":false, "missing":[super::MEDIA_AUTH_SCOPE,"docs:document.media:download"]});
        assert_eq!(
            parse_scope_check(&raw.to_string(), &required()).state,
            "missing"
        );
    }

    fn media_error(value: serde_json::Value, code: Option<i32>) -> String {
        super::format_lark_error(&Some(value), code, &["docs", "+media-download"])
    }

    #[test]
    fn shared_media_export_denied_does_not_blame_login() {
        let message = media_error(
            serde_json::json!({
                "type":"authorization","subtype":"permission_denied",
                "message":"current identity does not have export permission for this document media"
            }),
            None,
        );
        assert!(message.contains("分享者") && message.contains("无权导出"));
        assert!(!message.contains("重新登录") && !message.contains("docs:"));
    }

    #[test]
    fn media_download_forbidden_is_distinct_from_missing_scopes() {
        for err in [
            serde_json::json!({"type":"network","code":403,"message":"HTTP 403 Forbidden","log_id":"test403"}),
            serde_json::json!({"type":"authorization","subtype":"permission_denied","code":"403"}),
            serde_json::json!("HTTP 403 Forbidden"),
        ] {
            let message = media_error(err, Some(403));
            assert!(
                message.contains("403")
                    && message.contains("授权范围")
                    && message.contains("分享者")
            );
            assert!(!message.contains("表格") && !message.contains("docs:document.media:download"));
        }
        for code in [99991672, 99991676, 99991679] {
            let message = media_error(
                serde_json::json!({"type":"authorization","message":"permission denied","log_id":"abc"}),
                Some(code),
            );
            assert!(
                message.contains("飞书终端")
                    && message.contains(&code.to_string())
                    && message.contains("abc")
            );
            assert!(!message.contains("分享者"));
        }
    }

    #[test]
    fn media_permission_error_preserves_scope_hints() {
        let error = serde_json::json!({
            "message": "current identity does not have export permission for this document media",
            "missing_scopes": ["docs:document.media:download"],
            "log_id": "testid"
        });
        let message = super::format_lark_error(&Some(error), None, &["docs", "+media-download"]);
        assert!(message.contains("音视频原件") && message.contains("testid"));
        assert!(message.contains("docs:document.media:download") && !message.contains("表格"));
    }

    #[test]
    fn strips_ansi_colors() {
        assert_eq!(strip_ansi("\u{1b}[31;1m{\u{1b}[0m"), "{");
    }

    #[test]
    fn ok_when_command_reports_success() {
        let check = parse_scope_check(r#"{"ok": true}"#, &required());
        assert_eq!(check.state, "ok");
        assert!(check.missing.is_empty());
    }

    #[test]
    fn ok_when_granted_covers_all_required() {
        let mut granted = required();
        granted.push("im:message".to_string()); // 多授权不影响判定
        let json = format!(r#"{{"ok": true, "granted": {}}}"#, to_json(&granted));
        let check = parse_scope_check(&json, &required());
        assert_eq!(check.state, "ok");
        assert_eq!(check.granted.len(), required().len() + 1);
    }

    #[test]
    fn missing_derived_from_granted_list() {
        let mut granted = required();
        granted.retain(|scope| scope != "docs:document:export");
        let json = format!(r#"{{"ok": true, "granted": {}}}"#, to_json(&granted));
        let check = parse_scope_check(&json, &required());
        assert_eq!(check.state, "missing");
        assert_eq!(check.missing, vec!["docs:document:export".to_string()]);
        assert!(check.message.contains("docs:document:export"));
    }

    #[test]
    fn missing_from_error_envelope() {
        let raw = "\u{1b}[31;1m{\"ok\": false, \"error\": {\"type\": \"authorization\", \
                   \"subtype\": \"missing_scope\", \"message\": \"...\", \
                   \"missing_scopes\": [\"docs:document:export\"]}}\u{1b}[0m";
        let check = parse_scope_check(raw, &required());
        assert_eq!(check.state, "missing");
        assert_eq!(check.missing, vec!["docs:document:export".to_string()]);
    }

    /// 实测输出（本机 1.0.93，未登录）：missing 列的是"全部申请项"，
    /// 属"没有令牌"的连带结果，必须判 skipped，绝不能当作缺权限拦导出。
    #[test]
    fn not_logged_in_is_skipped_not_missing() {
        let raw = r#"{
          "_notice": {"update": {"current": "1.0.93", "latest": "1.0.97"}},
          "error": "not_logged_in",
          "missing": ["docx:document:readonly", "docs:document:export"],
          "ok": false
        }"#;
        let check = parse_scope_check(raw, &required());
        assert_eq!(check.state, "skipped");
        assert!(check.missing.is_empty());
    }

    /// 未登录时若带的是结构化 error 对象（另一种可能形态），同样不能判成 missing
    #[test]
    fn authentication_error_object_is_skipped() {
        let raw = r#"{"ok": false, "error": {"type": "authentication", "subtype": "token_expired"}, "missing": ["docs:document:export"]}"#;
        let check = parse_scope_check(raw, &required());
        assert_eq!(check.state, "skipped");
    }

    /// 已登录但确实缺项：顶层 missing 直接给出，判 missing
    #[test]
    fn logged_in_with_top_level_missing() {
        let raw = r#"{"ok": false, "error": "missing_scope", "missing": ["docs:document:export"]}"#;
        let check = parse_scope_check(raw, &required());
        assert_eq!(check.state, "missing");
        assert_eq!(check.missing, vec!["docs:document:export".to_string()]);
    }

    #[test]
    fn unknown_on_unparsable_output() {
        let check = parse_scope_check("boom", &required());
        assert_eq!(check.state, "unknown");
        assert!(check.missing.is_empty());
    }

    #[test]
    fn unknown_on_not_configured_error() {
        let raw = r#"{"ok": false, "error": {"type": "config", "subtype": "not_configured", "message": "not configured"}}"#;
        let check = parse_scope_check(raw, &required());
        assert_eq!(check.state, "unknown");
        assert!(check.message.contains("not configured"));
    }

    #[test]
    fn check_helper_defaults_to_unknown_state_string() {
        // 未登录场景不得被判成 ok（前端按 state == "missing" 才拦截，ok 会误导展示）
        let skipped: ScopeCheck = ScopeCheck::skipped("未登录");
        assert_eq!(skipped.state, "skipped");
        assert!(skipped.missing.is_empty());
    }

    #[test]
    fn whiteboard_source_extension_maps_syntax_types() {
        // 源码文件扩展名按语法类型落盘：mermaid→mmd、plantuml→puml，未知退化 txt
        assert_eq!(whiteboard_source_extension("mermaid"), "mmd");
        assert_eq!(whiteboard_source_extension("Mermaid"), "mmd");
        assert_eq!(whiteboard_source_extension("plantuml"), "puml");
        assert_eq!(whiteboard_source_extension("puml"), "puml");
        assert_eq!(whiteboard_source_extension(""), "txt");
        assert_eq!(whiteboard_source_extension("svg"), "txt");
    }

    fn to_json(scopes: &[String]) -> String {
        let quoted: Vec<String> = scopes.iter().map(|s| format!("\"{s}\"")).collect();
        format!("[{}]", quoted.join(", "))
    }
}
