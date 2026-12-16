<div align="center">

<img src="./docs/assets/banner.svg" alt="LarkReader 飞书文档与知识库批量下载工具" width="100%"/>

[![Version](https://img.shields.io/badge/version-0.5.1-blue)](https://github.com/LPK3215/LarkReader/releases/latest)
[![License](https://img.shields.io/badge/license-GPL--3.0--only-green)](./LICENSE)
[![Tests](https://img.shields.io/badge/tests-105%20passing-brightgreen)](#验证与实测)

</div>

# LarkReader · 飞书文档与知识库批量下载工具

把飞书文档、表格、图片、视频、音频和附件下载到电脑。可以一次下载整个知识库，按原目录保存，也可以只选几篇文档，或单独下载一个云盘文件。

**[下载 Windows x64 版](https://github.com/LPK3215/LarkReader/releases/latest)** · [使用说明](docs/USER_GUIDE.md) · [下载示例](docs/use-cases.md) · [项目官网](https://lpk3215.github.io/LarkReader/) · [更新日志](CHANGELOG.md)

## 快速开始

1. 安装 [Node.js 22 或更高版本](https://nodejs.org/)，再安装 LarkReader。Windows x64 选 `.exe` 即可，`.msi` 是另一种安装包，二选一。
2. 首次打开，按引导安装飞书官方命令行工具、配置飞书应用、登录自己的账号并选择保存目录。遇到授权问题可看[飞书配置说明](docs/FEISHU_AUTH.md)。
3. 在「工作台」粘贴飞书链接，按下表选择范围，点「扫描结构」。
4. 勾选需要的内容，确认保存目录，点「开始下载」。完成后点「打开目录」，或进入「本地阅读」离线查看。

| 想下载什么 | 粘贴哪种飞书链接 | 怎么选 |
| --- | --- | --- |
| 整个知识库 | 知识库页面 `/wiki/` | 保持默认的「展开整个知识库」，扫描后全选 |
| 一个目录和下面的所有页面 | 该目录的 `/wiki/` 链接 | 选「仅本节点及子树」，勾选父目录 |
| 单篇文档和里面的音视频 | 文档链接 `/docx/` | 选「仅本节点及子树」，勾选文档 |
| 单个视频、录音或其他云盘文件 | 文件链接 `/file/` | 直接扫描，勾选这个文件 |

## 能下载原视频和音频吗？

**可以。** 飞书提供原文件且你的账号有下载权限时，LarkReader 直接保存原件，不转码。

- **文档里的视频和录音**随文档下载。保持「下载文档中的原视频」和「下载文档中的原音频」开启。即使扫描时显示 0 个独立附件，也要勾选视频所在的文档。
- **表格、分栏、列表、引用、高亮块和预览卡片里的音视频**也会随正文保存。同一篇文档反复引用同一个文件，只下载一份。
- **多维表格的音视频附件**随数据表保存，文件名前缀对应导出的行号。
- **独立文件**直接勾选下载。文档里的音视频开关不影响单独勾选的文件。

比如下载一篇名为「培训记录」的文档，打开保存目录就能找到这些文件（省略排序编号）。

```text
培训记录.md
培训记录_images/讲义.png
培训记录_videos/演示.mp4
培训记录_audio/讨论.m4a
```

在「本地阅读」里点正文链接可用系统播放器打开。移动文档时把旁边的文件夹一起带走。

**能在线播放，为什么没下载到？** 先检查下载开关和「异常明细」。如果提示缺少授权，请在「飞书终端 → 授权范围」核对缺项，确认应用已开通后点「清除并重新登录」。如果提示当前账号无权导出原件，请联系分享者确认下载设置。外站播放器和直播链接不支持下载。[查看权限说明](docs/FEISHU_AUTH.md)

## 其他内容怎么保存？

| 飞书内容 | 下载到电脑后 |
| --- | --- |
| 文档 | Markdown（`.md`），图片保存在文档旁边，下载后可离线阅读 |
| 电子表格 | Excel（`.xlsx`）。开启「表格导出为纯数据」只保存计算后的值 |
| 多维表格 | 每张表保存为 `.ndjson`，每行一条记录，另附 `.manifest.json` 清单 |
| 云盘文件和知识库中的独立附件 | PDF、Word、ZIP 等按原文件保存，同名文件自动编号 |
| 画板 | 保存预览图。能取得 Mermaid 或 PlantUML 源码时，另存 `.mmd` 或 `.puml` |

**只读表格能下载吗？** 如果飞书拒绝直接导出，但仍允许账号读取单元格，LarkReader 会尝试用可读的值在本机生成 Excel。这样得到的表格不保留原公式、样式、合并单元格或图表。请先确认你有权保存这些数据。

## 🖼 界面预览

<div align="center">
<img src="./docs/screenshots/workspace-node-tree.png" alt="工作台：粘贴链接后勾选节点树，右侧导出设置与统计" width="82%"/>
<br><br>
<img src="./docs/screenshots/reader-view.png" alt="本地阅读：离线浏览导出的目录树与 Markdown 正文" width="82%"/>
</div>

## 权限与隐私

LarkReader 是独立开源工具，与飞书官方无隶属关系。登录和下载需要联网。软件通过飞书官方 `lark-cli` 访问你授权的内容，登录凭据由该工具在本机管理。下载文件保存在你指定的目录，不经过项目方服务器。

请只下载获准保存的内容，用于个人学习和备份。请遵守飞书条款和所在组织的数据规定，尊重原作者的权利，未经授权请勿传播或商用。涉及内容权利的问题可通过 [Issues](https://github.com/LPK3215/LarkReader/issues) 联系作者。

## 验证与实测

- v0.5.0 在真实飞书文档中下载了 **15 个视频、11 个音频**，逐个比对 SHA-256，均与上传原件一致。另一个测试页的 20 处引用对应 18 个文件，独立文件和多维表格附件也已核对。[查看测试清单](docs/manual-checklist.md)
- 105 项单元测试、10 项集成测试通过。另有[示例知识库下载结果](docs/e2e-download-case/)可查看目录、文件名和格式。

## 开发与贡献

项目使用 Tauri 2、Rust 和 Vue 3。当前发布页提供 Windows x64 安装包。从源码运行需要 Node.js 22+、Rust stable 及对应平台的 Tauri 构建依赖。

```powershell
npm install
npm run tauri dev
npm run verify
```

`npm run dev` 只启动网页界面。要测试登录和下载，请用 `npm run tauri dev`。

[功能与架构](docs/BACKEND.md) · [构建与发布](docs/release-and-update.md) · [常用脚本](scripts/README.md) · [贡献指南](CONTRIBUTING.md) · [安全问题反馈](SECURITY.md)

项目采用 [GPL-3.0-only](LICENSE) 许可。提交 PR 即表示同意贡献以同一许可发布。

## 🌐 社区认可

- [LINUX DO](https://linux.do) — 「新的理想型社区」，本项目在 LINUX DO 社区进行开源推广，感谢佬友们的支持与反馈。

## 👤 作者

**LPK3215** — [17538703215@163.com](mailto:17538703215@163.com)
