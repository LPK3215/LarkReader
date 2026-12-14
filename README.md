<div align="center">

<img src="./docs/assets/banner.svg" alt="LarkReader" width="100%"/>

<br>

[![Version](https://img.shields.io/badge/version-0.5.0-blue)](./docs/BACKEND.md)
[![License](https://img.shields.io/badge/license-GPL--3.0--only-green)](./LICENSE)
[![Tauri](https://img.shields.io/badge/Tauri-2-24C8DB?logo=tauri&logoColor=white)](https://tauri.app)
[![Rust](https://img.shields.io/badge/Rust-stable-DEA584?logo=rust&logoColor=white)](https://www.rust-lang.org)
[![Vue](https://img.shields.io/badge/Vue-3.5-4FC08D?logo=vuedotjs&logoColor=white)](https://vuejs.org)
[![Tests](https://img.shields.io/badge/tests-84%20passing-brightgreen)](#-验证与实测)
[![lark-cli](https://img.shields.io/badge/lark--cli-1.0.93-purple)](./docs/BACKEND.md)

**飞书文档 · 本地阅读与导出工具**

基于 Tauri 2 + Rust + Vue 3 的桌面应用。知识库递归导出，纯本地运行、数据不出机。

[核心功能](#-核心功能) · [架构](#-架构) · [快速开始](#-快速开始) · [验证与实测](#-验证与实测) · [FAQ](#-faq) · [🌐 产品主页](https://lpk3215.github.io/LarkReader/)

</div>

---

## 📖 简介

LarkReader 解决一个具体问题：**把飞书知识库变成你硬盘上可直接阅读、离线可用的文件**。

- **导出**：递归遍历知识库，Doc → Markdown（图片与内嵌视频本地化）、Sheet → XLSX（**只有只读权限的表格也能导出**：官方导出接口被拒时自动降级为读取单元格生成；工作台 / 设置里还可勾选「**表格导出为纯数据**」，让产物里全是算好的值，便于喂给脚本）、Bitable → NDJSON、file 附件 → 原样字节、画板（内嵌 mermaid / PlantUML 与独立 board 节点）→ 预览图 JPG/PNG + 正文保留 ```` ```mermaid ```` 源码块 + 源码单独落 `.mmd`/`.puml` 文件，整棵目录树按飞书层级与排序落盘；
- **阅读**：内置「本地阅读」页，直接浏览已导出的 Markdown 与图片，不依赖网络和飞书登录；
- **边界**：纯本地工具，无自建服务端、无遥测。凭据由官方 `lark-cli` 在本机托管，LarkReader 不保存飞书密码或 token。

> 完整的功能、接口、架构、验证状态和后续边界统一记录在 [后端功能与维护手册](docs/BACKEND.md)（唯一主文档，代码实现始终是最终依据）。

## 🎯 使用场景

当知识库内容多、目录深、要在网络不稳定的环境下翻阅已读资料时，LarkReader 可以帮你把内容备份到本地、用更顺手的方式阅读。详细示例与典型场景图见 [docs/use-cases.md](docs/use-cases.md)。

已用一个真实的飞书知识库做过端到端验证：[docs/e2e-download-case/](docs/e2e-download-case/) 是那次导出的完整产物，10 个顶层节点、40 项成功 / 0 失败 / 0 跳过，覆盖 docx 正文、Sheet、Bitable、文件附件、画板五类节点，目录层级与飞书一致。

## ✨ 核心功能

| 能力 | 说明 |
|---|---|
| 🔐 环境与认证 | 自动检测 Node.js / lark-cli / 应用配置 / 登录状态（并行检测，区分 5 种异常）；固定安装 `@larksuite/cli@1.0.93`，支持自动 / 手动双方式安装，自动失败重试 3 次并写入日志；设备码登录，设备码与授权链接可一键复制，配置向导自动弹浏览器；首次使用自动进入引导，设置页可重新运行引导 |
| 📄 单文档导出 | 接受 Wiki URL 或节点 token；Markdown 正文 + 图片并发下载（1–32 并发）并本地化 URL；同名自动 `(2)(3)` 编号不覆盖；事务式落盘，失败不留半截文件 |
| 🧩 内嵌内容还原 | 内嵌电子表格按子表渲染并另存 xlsx、单元格图片落盘、多维表格转 NDJSON、**内嵌画板（mermaid / PlantUML）出预览图 + 保留原始源码块 + 源码单独落 `.mmd`/`.puml` 文件**、`<html5-block>` 内容块还原、文档级表格转 Markdown 管道表、深层标题 `h7~h9` 保留层级、可还原标签（书签 / 按钮 / @提及 / 文献）就地转 Markdown；离线还原不了的内容在文末如实提示，不静默丢内容 |
| 🌲 Wiki 递归导出 | 保留目录层级与飞书排序；选文件夹自动含全部后代；循环 / 深度 ≤ 64 层 / 节点 ≤ 10,000 三重保护；同名知识库原子建目录不互覆 |
| 📊 表格与数据库 | Sheet → XLSX；Bitable 每张数据表 → NDJSON + `.manifest.json` 元数据（base_token / table_id / rev / 记录统计） |
| 🎬 音视频原件 | 工作台支持 `/file/` 云盘直链、`/docx/` 文档直链、知识库独立文件和多维表格附件字段。 可导出正文、卡片、表格、分栏、高亮块、引用和列表里的音视频原件。视频放在 `<文档名>_videos/`，录音、音乐等音频放在 `<文档名>_audio/`。工作台和设置中可分别关闭。同一文档内重复引用只下载一次，点击正文链接可用系统播放器打开。需要相应下载权限，不抓取外站播放器或直播内容 |
| 📎 文件附件 | Wiki 页面挂载的 `file` 节点（zip / pdf / docx 等）按原始字节下载，文件名 = 位置前缀 + 原标题，字节数与上传一致 |
| 🧭 后台任务 | 任务立即返回 ID 后台执行；9 阶段进度（总数 / 完成数 / 当前标题 / 预计剩余）；协作式取消并返回部分结果；历史持久化（24 小时 / ≤ 100 条） |
| 📚 本地阅读 | 新增 Reader 页：浏览导出目录、渲染 Markdown 与图片（data URL 内联），离线可用 |
| 🔄 应用内更新 | 设置页一键「检查更新」；下载进度可见；公钥签名校验；Windows 自动安装并重启，macOS/Linux 安装后自动 relaunch |
| 🧱 可靠性 | 结构化错误协议（`code / message / retryable`）、输出目录预检（可写性 + 磁盘空间）、设置临时文件 / 备份 / 回滚、临时故障指数退避重试、运行日志页 |

## 🏗 架构

<div align="center">
<img src="./docs/assets/architecture.svg" alt="LarkReader 分层架构" width="100%"/>
</div>

<div align="center">
<img src="./docs/assets/export-pipeline.svg" alt="导出流水线" width="100%"/>
</div>

前后端通过 Tauri IPC 通信：**32 个命令**，入参 camelCase / 出参 snake_case，业务错误统一走 `AppError{code, message, retryable}`，模型以 `src-tauri/src/models.rs` 与 `src/api/types.ts` 为准（改一侧必须同步另一侧）。

## 🛠 技术栈

| 层 | 技术 |
|---|---|
| 桌面框架 | Tauri 2 |
| 后端 | Rust stable（tokio / reqwest / pulldown-cmark / rayon / thiserror / tracing） |
| 前端 | Vue 3.5 + TypeScript ~6.0 + Vite 8 |
| 状态与 UI | Pinia 4 + Naive UI + Vue Router |
| 内容源 | `@larksuite/cli` 固定 `1.0.93`（子进程调用，凭据托管） |
| CI/发布 | GitHub Actions 三平台（Windows / macOS / Linux）出包，`v*` tag 触发；完整手册见 [docs/release-and-update.md](docs/release-and-update.md) |

## 📁 项目结构

```text
LarkReader/
├── src/                        # 前端（Vue 3 + TS，19 .vue + 19 .ts，约 7.8k 行）
│   ├── api/                    #   IPC 封装与类型契约（8 模块，types.ts 为唯一类型源）
│   ├── components/             #   业务组件（11 个，含 layout/ 布局组件）
│   ├── composables/            #   组合式函数（useTaskProgress / useMessage）
│   ├── stores/                 #   Pinia 状态（auth / task / settings / history / onboarding）
│   ├── views/                  #   页面（Workspace / Reader / History / Logs / Terminal / Settings / Onboarding）
│   └── styles/                 #   主题与组件样式
├── src-tauri/                  # Rust 后端（Tauri 2，13 模块 / 约 9.8k 行）
│   ├── src/                    #   commands / env / lark / extract / wiki / reader / markdown
│   │                           #   models / error / logger / isolated_browser / lib / main
│   ├── tests/                  #   集成测试 6 套件（真实下载类需登录环境）
│   └── Cargo.toml
├── docs/
│   ├── assets/                 # README 可视化资产（SVG，由脚本生成）
│   ├── scripts/                # SVG 生成脚本（Python，见 docs/scripts/README.md）
│   ├── e2e-download-case/      # E2E 测试库全量下载稳定快照（52 文件 / 19 种扩展名）
│   ├── e2e-fixtures/           # 测试库原始素材与生成脚本 gen_assets.py
│   ├── BACKEND.md              # 后端功能与维护手册（唯一主文档）
│   ├── USER_GUIDE.md           # 用户指南（面向最终用户：引导/下载/阅读/更新）
│   ├── manual-checklist.md     # 发布后人工验收清单（逐项过功能）
│   ├── release-and-update.md   # 构建 · 发版 · 应用内更新完整手册（环境、打包、签名密钥、CI、问题排查）
│   ├── FEISHU_AUTH.md          # 飞书登录与应用权限说明
│   └── LOGIN_ISSUE_20260905.md # 登录问题排查记录
├── scripts/                    # 仓库操作脚本：verify / clean-e2e / release / gen-latest（Node）+ sigcheck（Rust 验签自检）
└── .github/workflows/          # publish.yml：三平台发布流水线
```

## 🖼 界面预览

<div align="center">
<img src="./docs/screenshots/workspace-node-tree.png" alt="工作台：粘贴链接后勾选节点树，右侧导出设置与统计" width="82%"/>
<br><br>
<img src="./docs/screenshots/reader-view.png" alt="本地阅读：离线浏览导出的目录树与 Markdown 正文" width="82%"/>
</div>

## 🚀 快速开始

**普通用户（推荐）**：直接[下载安装包](https://github.com/LPK3215/LarkReader/releases/latest)（Windows MSI / macOS DMG / Linux AppImage、deb），跟随首次引导三步完成配置即可，日常操作见[用户指南](docs/USER_GUIDE.md)。
唯一前提：本机已安装 [Node.js 22+](https://nodejs.org)（官方 lark-cli 依赖它，cli 本体由应用自动安装）。

**开发者**（从源码运行/构建）：Node.js 22+（包管理器统一为 npm）+ Rust stable（建议 rustup 安装）。

```powershell
npm install
npm run tauri dev        # 带 Rust 后端的桌面开发窗口
```

首次启动会引导完成三步：

1. **环境体检**：自动安装固定版 `@larksuite/cli@1.0.93`（也可切手动方式复制命令自行安装）；
2. **应用配置**：`config init --new` 创建向导自动弹出浏览器，全程无需手动输入（详见 [FEISHU_AUTH.md](docs/FEISHU_AUTH.md)）；
3. **登录**：设备码登录，设备码与授权链接可一键复制，`ready` / `needs_refresh` 均视为有效登录态。

常用命令：

```powershell
npm run verify           # 发布门禁：fmt / clippy / 单测 / 前端构建，任一失败即停
npm run clean:e2e        # 清空 E2E 下载回归输出目录（跑批前必做）
npm run release -- <版本> # 发版：门禁 → 版本回写 → tag → 推送（产物走本机 CLI 路径，见 docs/release-and-update.md §0）
```

> `npm run dev` 仅启动前端（Vite）。完整功能需要真实 Rust 后端，请使用 `npm run tauri dev`。

## 📚 详细文档

| 文档 | 内容 |
|---|---|
| [docs/USER_GUIDE.md](docs/USER_GUIDE.md) | **使用说明（面向最终用户）**：界面总览、首次引导、知识库下载/扫描模式、本地阅读、历史、日志、设置、更新、FAQ |
| [docs/manual-checklist.md](docs/manual-checklist.md) | **人工验收清单**：安装发布版后逐项过功能，全绿再对外宣传 |
| [docs/BACKEND.md](docs/BACKEND.md) | 后端功能、32 个 Tauri 命令接口、数据结构、模块职责、验证状态（唯一主文档） |

| [docs/release-and-update.md](docs/release-and-update.md) | 构建 · 发布 · 应用内更新完整手册（环境、本地打包、签名密钥、GitHub Actions 三平台出包、问题排查） |
| [docs/FEISHU_AUTH.md](docs/FEISHU_AUTH.md) | 飞书自建应用创建、权限清单、登录链路说明 |
| [docs/e2e-download-case/](docs/e2e-download-case/) | E2E 测试库全量下载产物快照，可离线查看导出结构与命名规则（[线上原地址](https://qcny2iztd1p8.feishu.cn/wiki/EqbwwXaBni7EPukHctdcEh8YnHe?from=from_copylink)） |
| [docs/scripts/README.md](docs/scripts/README.md) | 本仓库可视化资产的生成脚本使用说明 |
| [scripts/README.md](scripts/README.md) | 仓库常用操作脚本说明 |

## ✅ 验证与实测

**工程基线（本机可重复验证）**：

```text
cargo fmt --all -- --check                 通过
cargo clippy --all-targets -- -D warnings  通过
cargo test --lib                           84 项通过
npm run build                              通过
```

**E2E 真实下载实测**（2026-09-05，真实飞书账号，测试库可反复复现）：

<div align="center">
<img src="./docs/assets/e2e-coverage.svg" alt="E2E 覆盖统计" width="100%"/>
</div>

- 实测大型知识库（A）：22 个顶层节点、143 篇文档、多级目录全量下载与分粒度下载；
- E2E 测试库 10 个顶层节点：**40 项成功 / 0 失败 / 0 跳过**，产物 52 文件、19 种扩展名、18 个附件字节级一致（详见 [docs/e2e-download-case/README.md](docs/e2e-download-case/README.md)，[线上原地址](https://qcny2iztd1p8.feishu.cn/wiki/EqbwwXaBni7EPukHctdcEh8YnHe?from=from_copylink)）；
- 扫描模式覆盖：[docs/scan-mode-comparison.md](docs/scan-mode-comparison.md) · Auto 模式（仅导出本节点，1 项）vs FullSpace 模式（展开整个知识库，40 项，前端默认）；
- 父文档带子页面整棵导出、空文档 / 超长标题 / 特殊字符文件名清洗与还原、重复导出自动编号。

## ❓ FAQ

<details>
<summary><b>需要自建服务器吗？我的数据会上传吗？</b></summary>

不需要、不会。LarkReader 是纯本地工具：无自建服务端、无遥测。内容通过你本机的 `lark-cli`（你自己的飞书账号 OAuth 授权）拉取，所有产物只写到你选择的本地目录。
</details>

<details>
<summary><b>飞书账号密码存在哪里？</b></summary>

LarkReader 不保存、也不接触飞书密码或 token。凭据由官方 `lark-cli` 在本机托管，LarkReader 只负责发起设备码登录和检测登录状态。
</details>

<details>
<summary><b>支持哪些内容类型？</b></summary>

Doc（docx 正文 → Markdown + 图片与内嵌视频本地化）、Sheet → XLSX、Bitable → NDJSON（含 manifest 元数据）、`file` 节点附件（zip / pdf / docx 等原样字节）、画板（文档内嵌 mermaid / PlantUML → 预览图 JPG/PNG + 正文原始 mermaid 源码块 + 独立 `.mmd`/`.puml` 源码文件；知识库里独立的 board 节点 → 预览图 JPG/PNG + 独立 `.mmd`/`.puml` 源码文件）。不支持或失败的节点会在结果中分类如实上报，不会伪装成功。
</details>

<details>
<summary><b>重复导出会覆盖之前的文件吗？</b></summary>

不会。同名文件自动使用 `(2)`、`(3)` 等后缀；每次导出还会先写临时文件、成功后再原子提交，失败不会留下半截文件。
</details>

<details>
<summary><b>为什么锁死 lark-cli 1.0.93？</b></summary>

lark-cli 的写类命令（media-preview / workbook-export / record-list 等）有输出路径白名单等行为约束，固定已验证版本才能保证导出链路稳定可复现。版本不兼容时环境体检会明确报告并支持一键自动安装。
</details>

<details>
<summary><b>支持哪些平台？</b></summary>

Tauri 2 跨平台：Windows / macOS / Linux。推送 `v*` tag 后由 GitHub Actions 在三个平台出包并**正式发布**到 GitHub Releases（非 draft），应用内更新可直接拉取。

> **当前版本说明**：Releases 目前提供 **Windows（x64）安装包**（`.exe` NSIS 安装器 = 应用内更新通道，`.msi` 为备用安装包）。macOS / Linux 安装包由 CI 矩阵构建，暂未提供，这两个平台可参照「快速开始 → 开发者」从源码自行构建使用。
</details>

## 🤝 贡献

欢迎任何形式的贡献：提 issue、修 bug、补文档、加功能。动手前请先阅读 [CONTRIBUTING.md](CONTRIBUTING.md)（提交规范、前后端契约、`npm run verify` 门禁要求）；安全问题请勿公开 issue，走 [SECURITY.md](SECURITY.md) 说明的私密安全公告渠道。

## ⚖️ 使用声明

- 本项目是一个**飞书开放平台 API 的学习实践项目**——如同学习一门编程语言后写一个应用来练手，项目内的接口本质上都是对飞书官方 API 的调用。通过**官方 Open API** 与官方 lark-cli、以使用者自己的账号授权，读取其**有权限查看**的内容；不破解、不绕过任何权限机制
- 导出内容的**版权归原作者所有**，仅限个人学习与备份，**请勿用于传播或商业用途**
- 使用者需自行遵守飞书用户协议、开放平台条款及所在组织的数据安全规定；因违反前述规定产生的后果由使用者自行承担
- 作者不对使用者的滥用行为负责；如权利人认为本工具存在侵权，请通过 [Issues](https://github.com/LPK3215/LarkReader/issues) 联系，将积极配合处理

## 📄 许可证

本项目以 [GPL-3.0-only](LICENSE) 授权。提交 PR 即表示同意贡献以同一许可发布。
版权年份：2026。

## 🌐 社区认可

- [LINUX DO](https://linux.do) — 「新的理想型社区」，本项目在 LINUX DO 社区进行开源推广，感谢佬友们的支持与反馈。

## 👤 作者

**LPK3215** — [17538703215@163.com](mailto:17538703215@163.com)

## 📋 更新日志

### 0.5.0（2026-12-14）

- 新增原始视频和音频下载，工作台可分别开关。支持直接粘贴飞书云盘文件和文档链接。
- 支持文档表格、分栏、高亮块、列表和多维表格附件字段中的音视频。正文链接指向本地原件。
- 根据文件头补全或纠正常见音视频后缀，保留同名的不同文件，避免把 TypeScript 源码当作视频。

### 0.4.0（2026-11-13）

- feat：**画板导出保留源码**——飞书画板本质是「源码 + 渲染」，导出不再只给一张图，三种形态都产出
  「预览图 + Markdown 内嵌源码块 + 独立源码文件」：文档内嵌画板、Markdown 正文残留 `<whiteboard>` 标签、
  独立画板文件节点、board/whiteboard 节点直出，源码单独落 `.mmd` / `.puml` 文件；源码导出失败时不静默，
  预览图已保存时正文留可见提示并计入文档错误，整篇文档标为部分成功；
- feat：前端配套——画板类型色与图标、勾选计数「画板」、任务阶段「导出画板」（进度条 8 → 9 阶段）；
- docs：E2E 用例归档第 10 个顶层节点（画板文档），全量 **40 项成功 / 0 失败 / 0 跳过**、52 文件 / 19 种扩展名；
- chore：**应用内更新签名公钥已轮换**（v0.3.0 私钥丢失）——v0.3.0 及更早版本的用户无法通过应用内更新直接升到
  0.4.0，需从 Releases 手动下载安装一次，0.4.0 之后恢复正常；新增签名自检工具 `scripts/sigcheck`。

### 0.3.0（2026-10-16）

- feat：**内嵌内容与极端排版还原**——用 lark-cli 写入端造了两轮共 15 个"刁钻"在线文档
  （公式 / 符号地狱、多层嵌套、超链接地狱、大体积宽表、下拉 / 数字格式 / 冻结 / 隐藏 / 分组、
  扩展块与导出外壳边界），逐篇导出对拍后补齐还原能力：内嵌电子表格按子表渲染并另存 xlsx、
  表格单元格图片落盘、`<html5-block>` 内容块还原、文档级 `<table>` 转 Markdown 管道表、
  深层标题 `h7~h9` 保层级、可还原标签（书签 / 按钮 / @提及 / 文献）就地转 Markdown；
- feat：导出结束统一"残留标签"提示——离线还原不了的内容在文末如实列出，不静默丢内容；
- fix：docx 直链标题兜底（正文无标题块时用首个 `# 一级标题`），文件名安全化加固
  （控制字符、截断后尾点 / 空格）；
- chore：修绿发布门禁 `cargo fmt` / `cargo clippy -D warnings`；lib 单测 65 → 84（两轮共新增 19 个）。

### 0.2.3（2026-10-09）

- feat：**表格「纯数据」导出开关**（设置 → 导出行为）——开启后电子表格只写算好的值，不保留公式与样式，
  适合把产物喂给脚本；关闭（默认）时优先官方导出版式，公式保留为公式；
- fix：登录授权浏览器改为 Chrome 优先（原先 Edge 优先），Chrome 缺失时才退 Edge，两者都没有才用系统默认浏览器；
- fix：**「读单元格」降级路径全挂**——`+csv-get` 的 `--include-row-prefix` 是布尔 flag，写成
  `--include-row-prefix false` 会被判为位置参数直接报错，只读文档的表格导出降级路径整体失效；改用默认前缀，
  由 `strip_row_annotations` 精确剥离 `[row=N] `；
- fix：`settings.json` 新增字段用 `#[serde(default)]` 读取，老用户升级不会被判「配置损坏」。

### 0.2.2（2026-10-09）

- fix：**只读文档也能导出表格**——官方「导出任务」接口要求文档本身允许导出，只读协作者必被拒
  （服务端码 `1069902`）；现在导出表格被拒时**自动降级**：改用 `+workbook-info` / `+csv-get` 读取
  单元格数据、本地生成 xlsx（只有值，公式为计算结果），彻底绕开文档级导出限制（[#1](https://github.com/LPK3215/LarkReader/issues/1)）；
- fix：权限报错**按错误码分流**（`99991679` 缺 scope / `1069902` 文档级不可导出 / `1063002` 非所有者），
  并透出 `错误码` 与 `log_id`，不再把"文档不让导出"误判成"应用没开权限"；
- feat：**隔离浏览器授权**——创建应用与登录授权自动用独立 profile 的干净浏览器（Edge 优先）打开，
  绕开日常浏览器"点开通并授权毫无反应"的环境问题；首次手机扫码后登录态常驻该 profile；
- feat：**登录面板二维码**（本地渲染，不联网不写临时文件）与"请勿重复发起"提示；
- feat：**授权范围巡检**与缺项拦截：登录后自动 `auth check`，缺项时在导出前拦下并提供「清除登录态并重新登录」。

### 0.2.1（2026-10-08）

- fix：补 `docs:document:export` 权限点，修复「电子表格导出失败」——应用后台未开通该权限时，`sheets +workbook-export` 必然报 `user lacks permission for the requested resource`（[#1](https://github.com/LPK3215/LarkReader/issues/1)）；
- fix：权限类报错透出 lark-cli 返回的 `missing_scopes` / `console_url`，并新增中文权限引导文案；
- docs：修正 `FEISHU_AUTH.md` 中表格导出的权限映射（走 drive「创建导出任务」API，需 `docs:document:export` 而非 `sheets:spreadsheet:read`）。

### 0.2.0（2026-09-15）

- feat：首次启动合规确认页——勾选同意使用声明后才进入引导，知情同意落实到使用侧；
- fix：本地阅读空态改为自上而下整页滚动排布，修复来源列表被截断与中部大片空白；
- docs：新增使用声明、非隶属声明、社区认可与界面截图，新增项目概览页，修正说明中的失实描述。

### 0.1.0（2026-09-05，开发中）

- feat：本地阅读（Reader）页——浏览导出目录、渲染 Markdown 与图片，离线可用（`reader.rs` + 3 个 IPC 命令）；
- feat：首次使用自动进入引导页（路由守卫），设置页新增「重新运行引导」入口；
- feat：lark-cli 安装支持自动 / 手动双方式，自动安装失败重试 3 次并写入运行日志；
- feat：登录环节设备码与授权链接均可一键复制（引导页 + 飞书终端页）；
- feat：运行日志页与后端日志查询命令（`list_log_files` / `read_log_file` / `open_log_dir`）；
- feat：环境管理页面与退出登录（`logout`）；`config init --new` 向导自动弹浏览器；
- fix：登录改为单次阻塞式设备码等待（轮询会导致验证码失效）；
- fix：修复取消或超时后 lark-cli 子进程残留问题；
- chore：包管理器从 pnpm 迁移到 npm；剥离浏览器 mock 回退，仅保留真实 IPC；
- ci：Tauri 三平台发布流水线；docs：GPL-3.0 许可、贡献与安全说明。
