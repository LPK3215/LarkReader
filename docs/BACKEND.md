# LarkReader 后端功能与维护手册

> 当前状态：2026-10-16。本文是后端功能、接口和验证状态的唯一主文档；代码实现始终是最终依据。

## 1. 项目定位

LarkReader 是基于 Tauri 2 和 Rust 的飞书文档**导出与本地阅读**工具。后端通过固定版本 `lark-cli 1.0.93` 获取飞书内容，负责环境检测、登录、文档预览、Markdown 与图片落盘、知识库遍历、批量任务及 Sheet/Bitable/文件附件导出；导出的本地目录由「本地阅读」页（/reader）离线渲染成可读文档。

当前后端已经具备可用版本所需的核心能力。前端展示与交互不属于本文范围。

## 2. 当前功能

### 2.1 环境与认证

- 检测 Node.js、lark-cli、飞书应用配置和用户登录状态。
- 配置检测与登录检测并行执行。
- 区分未安装、未配置、未登录、版本不兼容和检测失败。
- 自动安装已验证的 `@larksuite/cli@1.0.93`。
- 支持设备码登录（单次阻塞式等待验证码，不再轮询以免使验证码失效）。
- `ready` 和 `needs_refresh` 均视为有效用户登录状态。
- 后端不保存飞书密码或自行维护 token，凭据由 lark-cli 管理。

### 2.2 单文档处理

- 接受飞书 Wiki URL 或节点 token。
- 获取真实文档标题和 Markdown 正文。
- 统计 Unicode 字符数量。
- 使用 Markdown 解析器识别图片，并按源码位置精确替换本地引用。
- 相同图片 URL 去重下载。
- 图片下载并发数由 `Settings.concurrency` 控制，范围为 1–32。
- 图片失败会生成部分成功结果，不会错误报告为完全成功。
- 可通过 `Settings.download_images` 关闭图片下载。视频和音频由 `Settings.download_videos`、`Settings.download_audio` 分别控制，默认开启，兼容旧配置。
- 内嵌音视频在表格转换前处理。按 MIME 或文件扩展名识别卡片与行内附件，按文档内的文件 token 去重，通过 `docs +media-download --as user` 串行下载原件。只将校验通过的文件移入 `<文档名>_videos/` 或 `<文档名>_audio/`，正文写相对链接。失败时保留音视频名称，文档标记为部分成功。
- 飞书可能给 MPEG-TS 和 TypeScript 附件返回相同的文本 MIME。下载开启时，先将类型不明的 `.ts` 暂存并检查连续五个传输包的包头。通过检查才写入视频目录，否则保留原附件标签。下载关闭时不请求文件，类型不明的 `.ts` 也保留原标签。
- `ExtractResult.video_paths` 和 `ExtractResult.audio_paths` 分别记录成功落盘的视频、音频路径，合并到对应文档的 `items[].paths`，第一项仍为 Markdown 文件。扫描阶段只统计节点。
- 文档先写入临时位置，成功后再提交到正式目录。
- 同名文件自动使用 `(2)`、`(3)` 等后缀，避免覆盖。
- 文件名兼容 Windows 非法字符、保留名称和超长 Unicode 标题。
- 内嵌富对象还原：内嵌电子表格（按引用里的 `sheet-id` 只渲染对应子表、同工作簿只落一份 xlsx）、
  表格单元格图片下载落盘并本地化、`<html5-block>` 内容块（读 `reference_map` 按 `data-ref` 取回）、
  文档级原生 `<table>` 转 Markdown 管道表（含 `colspan` / `rowspan` 与行内样式）、深层标题
  `h7~h9` 保层级。
- 内嵌画板：`docs +fetch --doc-format markdown` 会把 `<whiteboard>` 块渲染成
```` ```mermaid ```` / ```` ```plantuml ```` 代码块（无 token 标签），此时 `find_rich_refs` 认不出；
仅在检测到这类围栏时回取一次 `--doc-format xml`，按 type + 内容把围栏与
`<whiteboard token=...>` 块配对，配对成功即导出预览图（`_images/wb_tag_XX.jpg`），
并把围栏替换为「`![画板](...)` + 原始 ```mermaid 源码块」，同时把源码单独落一份
`_images/wb_tag_XX.mmd`（plantuml 画板为 `.puml`）——图形离线可读、结构源码可复制、
源码文件防丢失，三者都不丢（飞书画板本质是「源码 + 渲染」，与思维导图同理）；
配对/导出失败保留围栏原文（mermaid 源码本身可读），并计入文档错误提示，不静默丢内容。
- 内嵌画板标签形态（markdown 正文残留 `<whiteboard token=...>` 标签）：导出预览图的同时
经 `whiteboard +export --output-type source` 取原始源码，正文替换为「图片 + 源码块」，
并单独落 `.mmd`/`.puml` 源码文件。
- 源码导出失败不静默：预览图已保存时正文留可见提示并计入文档错误，整篇文档标为部分成功。
- 服务端标签处理：`bookmark` / `button` / `cite`（@用户 / @文档 / 文献）就地转 Markdown；
  其余离线还原不了的标签保持原文，并在正文文末统一提示（不静默丢内容）。
- 标题兜底与文件名加固：正文无 `<title>` 时用首个 `# 一级标题` 兜底；控制字符换 `_`，
  截断到 100 字后再收尾，避免产生 Windows 非法文件名。

### 2.3 Wiki 知识库

- 递归读取并保留目录层级与飞书排序。
- 选择文件夹时自动包含所有后代项目。
- Doc 节点若带子页面（父文档 + 子文档），导出父文档本体后继续递归导出全部子页面，子页面落入父文档目录。
- 选择判断使用预计算集合，避免重复遍历造成 O(n²) 查询。
- 设有循环、最大深度 64 层和最多 10,000 节点保护。
- 导出根目录使用原子创建，同名知识库不会互相覆盖。
- Doc 导出为 Markdown 和本地图片、视频、音频等资源。
- Sheet 导出为 XLSX。
- Bitable 的每张数据表导出为 NDJSON，并随 lark-cli 生成同表名的 `.manifest.json` 元数据（base_token/table_id/rev/记录统计等）。
- 画板节点（`board` / `whiteboard` 类型）导出为预览图（JPG/PNG）+ 源码文件（`.mmd`/`.puml`）
并落入所属目录，任务阶段单独显示「导出画板」；源码导出失败时报错提示重试（预览图已保存）。
- 独立文件节点和云盘 `/file/` 直链使用 `drive +preview --type source_file`，下载到临时目录并校验长度。直链用 `drive metas batch_query` 查询标题。文档中的文件引用和有音视频文件名的知识库文件链接也使用源文件下载。
- 文件头用于识别部分无后缀、通用后缀和后缀错误的媒体。只调整本地文件名，不转码。共享容器和未识别的格式可能仍需参考原始名称或 MIME。
- 多维表格记录导出后，按 manifest 的附件列解析 NDJSON，逐个调用 `base +record-download-attachment`。按行号和序号保存音视频，不改写记录。没有开启音视频下载时不扫描记录。
- 不支持的节点、文档失败、特殊资源失败分别报告。
- 返回统一 `items` 列表，同时保留文档结果、特殊导出、失败和跳过分类。

### 2.4 后台任务体验

- `start_extract_wiki` 创建任务后立即返回任务 ID，Wiki 扫描也在后台执行。
- 状态：`pending`、`running`、`completed`、`failed`、`cancelled`。
- 当前实际阶段：排队、检查输出目录、扫描知识库、导出文档、导出表格、导出多维表格、导出画板（board）、下载附件（file）、收尾整理（`finished` 是终态，不计入阶段流程条）。
- 进度包含总数、完成数、当前标题、路径、项目类型、成功/失败数和错误列表。
- 返回创建、开始、完成时间，已运行时间及有足够样本时的预计剩余时间。
- 取消信号会进入文档、图片和特殊导出流程，并终止当前受控子进程。
- 取消后返回 `cancelled: true`、实际完成数及部分结果。
- 完成结果可重复读取，不会因一次查询而消失。
- 支持主动删除任务结果和列出任务历史。
- 历史持久化到本地，保留最近 24 小时且最多 100 条，按完成时间淘汰最旧记录。

### 2.5 本地阅读（Reader）

- 纯本地文件系统操作，不依赖飞书登录/网络；读取路径来自用户在前端显式选择/浏览的目录。
- `list_reader_dir` 一次列一层（惰性加载），目录优先、按名称（忽略大小写）排序。
- `read_reader_md` 仅允许 `.md`/`.markdown`，带 8 MiB 上限；`read_reader_binary` 读取图片等二进制资源并拼 data URL，16 MiB 上限，MIME 按扩展名推断。
- 导出的图片资源目录（`{stem}_images`）识别约定在 `reader::is_images_dir_name`，前端树弱化展示、不可展开。
- markdown 渲染在前端完成（markdown-it）；图片相对路径按「md 同目录」解析回本地并 base64 内联，CSP 已放行 `data:`，离线可读。

### 2.6 文件、配置和可靠性

- 输出前创建临时探测文件，确认目录真实可写。
- 输出预检返回磁盘可用字节数。
- 提供只接受现有绝对目录的安全打开目录命令。
- 设置保存采用临时文件、备份和回滚流程。
- 配置损坏时备份原文件、恢复默认设置并通过状态接口返回警告。
- 默认输出目录优先使用 Documents，其次为用户目录、当前目录和系统临时目录，不生成空路径。
- 外部命令同时读取 stdout/stderr，避免大输出管道死锁。
- 快速检查超时 15 秒，普通操作 120 秒，独立文件和音视频原件每个 1800 秒，交互登录/配置 600 秒。
- 临时网络或命令故障最多重试三次，采用 1 秒、2 秒退避；永久性错误不盲目重试。
- 写类命令（media-preview/workbook-export/record-list/drive-preview）受 lark-cli 1.0.93 输出路径白名单约束，统一通过“把子进程 cwd 设为输出目录所在目录”的方式写入任意用户目录。
- **布尔 flag 必须写成 `--flag=false`**：lark-cli 把 `--flag false` 解析成「布尔 flag + 位置参数」，直接报 `positional arguments are not supported`。`+csv-get --include-row-prefix` 踩过一次，后果是整条"读单元格"降级路径全挂；且关掉前缀后 CLI 会给每行留一个空格，空行被写成 `" "`。现用默认前缀 + `strip_row_annotations` 剥离。
- **表格导出模式**：`lark::SheetExportMode::Official`（官方导出版式优先，被 `1069902` 拒时自动降级为读值）与 `SheetExportMode::PureData`（直接读单元格生成，只有值、无样式）。由设置项 `Settings.export_pure_data` 决定，`#[serde(default)]` 保证旧 `settings.json` 兼容。
- 输出目录带 `..` / `.` 段时先做词法展开，避免 Windows 下路径字符串不一致导致 rename 失败。
- Tauri CSP 已启用。

## 3. Tauri 接口

| 命令 | 主要参数 | 返回 | 说明 |
|---|---|---|---|
| `check_env` | — | `EnvStatus` | 检测运行环境、配置和登录 |
| `setup_lark_cli` | — | `String` | 安装固定版本 CLI 并返回版本 |
| `start_app_init` | `brand`, `lang` | `AppInitStatus` | 后台流式启动创建向导（`config init --new`），立即返回 |
| `get_app_init_status` | — | `AppInitStatus` | 轮询创建向导状态：running / url / stage / error |
| `start_login` | — | `DeviceInfo` | 发起设备码登录（返回 `device_code` + `verification_url`，不自动开浏览器） |
| `complete_login` | `device_code` | `LoginResult` | 完成设备码登录 |
| `check_scopes` | — | `ScopeCheck` | 巡检当前 token 的授权范围（`lark-cli auth check`），缺项时界面拦截导出 |
| `qr_svg` | `text` | `String` | 把授权链接渲染成二维码 SVG（`qrcode` crate，纯本地、不写文件） |
| `open_isolated_browser` | `url` | `String` | 用隔离 profile（`{config_dir}/LarkReader/auth-browser-profile`）拉起系统浏览器打开链接；创建向导页与授权页共用 |
| `logout` | — | — | 退出登录 |
| `purge_auth_data` | — | `String` | 清除所有授权与本机登录信息，一键重置登录态 |
| `get_settings_status` | — | `SettingsStatus` | 获取设置及配置恢复警告 |
| `set_settings` | `settings` | — | 验证可写性并持久化设置 |
| `preflight_output_dir` | `path` | `OutputPreflight` | 检查可写性和磁盘空间 |
| `open_output_dir` | `path` | — | 使用系统文件管理器打开目录 |
| `get_wiki_tree` | `wiki_url`, `scan_mode?` | `WikiNode` | 获取完整 Wiki 树（`scan_mode`：`auto` 只扫该节点子树 / `full_space` 整库展开；接口默认 `auto`，前端默认传 `full_space`） |
| `count_exportable` | `selected_tokens?` | `ExportableCount` | 统计所选节点中实际会导出的项目数（复用最近一次扫描缓存，不重复扫树） |
| `start_extract_wiki` | `wiki_url`, `output_dir?`, `selected_tokens?`, `scan_mode?` | `String` | 创建后台任务并立即返回 ID（`scan_mode` 同 `get_wiki_tree`） |
| `get_progress` | `task_id` | `Progress` | 查询任务状态和阶段 |
| `cancel_task` | `task_id` | — | 取消活动任务 |
| `get_task_result` | `task_id` | `WikiTaskResult` | 非破坏性读取完成结果 |
| `dismiss_task_result` | `task_id` | — | 删除指定完成结果 |
| `list_task_history` | — | `Vec<WikiTaskResult>` | 查询最近任务历史 |
| `list_log_files` | — | 日志文件列表 | 查询运行日志文件 |
| `read_log_file` | 文件标识 | 日志文本 | 读取日志内容（有体积上限） |
| `open_log_dir` | — | — | 在文件管理器中打开日志目录 |
| `list_reader_dir` | `path` | `Vec<ReaderEntry>` | 本地阅读：列目录一层子项（惰性加载） |
| `read_reader_md` | `path` | `String` | 本地阅读：读取 .md 文本 |
| `read_reader_text` | `path` | `String` | 本地阅读：读取文本类附件（txt/csv/json/xml/log 等白名单扩展名，8 MiB 上限） |
| `read_reader_binary` | `path` | `ReaderBinary` | 本地阅读：读取二进制资源（data URL，16 MiB 上限） |
| `open_reader_media` | `root`, `path` | — | 校验真实路径位于阅读目录内且为音视频文件，交由系统播放器打开 |
| `find_first_reader_doc` | `path` | `Option<String>` | 本地阅读：在目录树中查找第一篇 Markdown 文档（用于「历史 → 应用内阅读」自动定位） |

> **`config init --new`（创建/配置飞书自建应用）的调用分工**
>
> 该命令是**阻塞式浏览器向导**：lark-cli 打印创建向导 URL 后阻塞等待用户在浏览器完成
> 创建，官方对 AI/agent 的用法就是「后台运行、从输出读取验证 URL」。因此：
>
> - `start_app_init` + `get_app_init_status`（界面实际使用）：后台线程流式执行 `config init --new`，
>   逐行回调；`extract_first_url` 从输出行中读取首个 http(s) 链接写入状态。前端
>   `AppConfigGuide` 面板轮询（700ms），拿到 `url` 即自动打开浏览器并给出
>   「重新打开链接 / 链接放入剪贴板」兜底，浏览器完成后命令结束，面板自动回抛 recheck
>   重跑环境体检，全程无需手动输入。单进程同时只允许一个向导（重复发起返回错误）。
> - URL 提取规则与命令行输出格式解耦（兼容 ANSI 着色、中文前缀、大小写），只认 http(s)
>   头；后端单测 `url_tests` 覆盖各类行形态。

所有命令错误统一序列化为：

```json
{
  "code": "AUTH_REQUIRED",
  "message": "飞书未登录或 token 已过期，请重新登录",
  "retryable": false
}
```

## 4. 主要数据含义

### `WikiExtractResult`

- `wiki_name`：本次导出的知识库名称（顶层根节点标题）。
- `output_root`：本次知识库导出的根目录。
- `total` / `completed_count`：计划项目数与实际已处理项目数。
- `success_count` / `partial_count` / `failed_count`：汇总状态。
- `cancelled`：是否被用户取消。
- `results`：文档结果。
- `exports`：Sheet/Bitable/文件附件成功结果。
- `failures`：文档失败。
- `export_failures`：特殊资源导出失败。
- `skipped`：不支持而跳过的节点。
- `items`：供调用方统一展示的全部项目结果（含 status 与产出路径列表）。

### `Progress`

- `status` 表示任务生命周期，`phase` 表示当前业务步骤。
- `total` 在 Wiki 扫描完成前可以为 0；此时应显示“正在扫描”，而不是百分比。
- `estimated_remaining_seconds` 只是基于当前平均速度的估算，样本不足时为 `null`。

## 5. 模块结构

| 文件 | 职责 |
|---|---|
| `commands.rs` | Tauri 接口、设置存储、任务生命周期与历史 |
| `env.rs` | Node/CLI/配置/登录检测与初始化 |
| `lark.rs` | lark-cli 执行、超时、取消、重试、JSON 解析，以及写命令的 cwd 白名单约束 |
| `extract.rs` | 单文档预览、导出、图片下载、事务提交和输出路径词法清理 |
| `media/base.rs` | 多维表格记录中的音视频附件下载与按行命名 |
| `media.rs` | 内嵌音视频识别、去重、大小校验和 Markdown 相对链接生成 |
| `wiki.rs` | Wiki 遍历、选择、目录映射与批量导出（Doc/Sheet/Bitable/File 分流） |
| `markdown.rs` | 图片解析、URL 替换和安全文件名 |
| `reader.rs` | 本地阅读：目录导航、md 文本读取、文本类附件预览、二进制资源 data URL、查找首篇文档（纯本地，不依赖登录/网络） |
| `models.rs` | 可序列化数据模型（含 `WikiNodeType::File`、`TaskPhase::ExportingFile`） |
| `error.rs` | 结构化统一错误协议 |
| `logger.rs` | 结构化运行日志与日志文件管理 |
| `lib.rs` | 应用初始化、状态恢复和命令注册 |

## 6. 当前验证状态

### 6.1 工程基线（本机可重复验证）

```text
cargo fmt --all -- --check                 通过
cargo clippy --all-targets -- -D warnings  通过
cargo test --lib                           84 项通过
cargo build                                通过
npm run build                              通过
```

仓库内的集成测试套件需要已登录的真实 lark-cli 环境才能完整运行：

- `tests/full_suite.rs`（A 组纯函数可不登录，B 组起需登录）
- `tests/integration.rs`、`tests/logged_in_flow.rs`、`tests/new_user_flow.rs`
- `tests/z_tmp_big_download.rs`（真实下载回归入口，产物落入 `e2e_download_tmp_big/`）

### 6.2 真实飞书账号验证覆盖（2026-09-05）

- 环境、应用配置和用户身份检测；
- 真实文档标题与 Markdown 预览；
- 一篇 9,998 字、5 张图片的文档完整导出；
- 一篇 4,961 字、18 张图片的文档完整导出；
- 重复导出自动编号且不覆盖；
- 空输入、无效 URL 和垃圾输入错误处理；
- 实测大型知识库（A）22 个顶层节点、143 篇文档、多级目录的 Wiki 全量下载与分粒度下载；
- E2E 测试库 10 个顶层节点全量下载：**40 项成功 / 0 失败 / 0 跳过**，产物 52 文件、19 种扩展名、含 18 个文件附件（详细规模见 `docs/e2e-download-case/README.md`）；
- Doc 图片下载与 Markdown 内 URL 本地化（离线可渲染）；
- **Sheet 真实导出 XLSX、Bitable 真实导出 NDJSON（含 manifest）**；
- **file 文件附件真实下载（18 个附件、17 种扩展名，字节级往返一致、文件名/扩展名还原）**；
- 父文档带子页面（如 01 目录页下 3 子文档）整棵导出；
- 目录空壳页自身正文、空文档、超长标题、特殊字符文件名的清洗与还原。

验证边界：后台任务历史、打开目录、损坏配置恢复等接口已通过代码检查、构建与真实链路覆盖，但最合适的终验是正式 UI 接入后的一次桌面端交互验收。

## 7. 构建与验证

```powershell
cd src-tauri
cargo fmt --all -- --check
cargo clippy --all-targets -- -D warnings
cargo test --all-targets
cargo build

cd ..
npm run build
```

开发启动：

```powershell
npm run tauri dev
```

## 8. 后续增强边界

以下是未来版本能力，不是当前核心缺陷：

- 暂停与继续；
- 应用重启后的导出断点续传；
- 基于远端更新时间或内容摘要的增量导出；
- 更准确的导出空间预估；
- 多个 Wiki 任务的全局并发调度；
- PDF、DOCX 等额外输出格式。
