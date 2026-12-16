# LarkReader 飞书登录授权与权限体系说明

> 定位：专门说明「飞书登录」与「应用权限」的全部细节——它们分几层、各是什么、层与层之间的关系、为什么有的环节不出现权限勾选、出现权限问题时怎么排查。
> 依据：本项目真实代码（`src-tauri/src/{lark.rs,env.rs,commands.rs,models.rs}`）与已发生的真实报错。代码实现始终是最终依据。

---

## 1. 一句话模型：两层凭证 + 一次用户授权

飞书的鉴权体系在 LarkReader 中拆成 **互相独立的两层凭证**，外加业务操作时逐资源的权限判断：

```
┌─────────────────────────────────────────────────────────────┐
│  ① 应用层凭证（App）        ② 用户层授权（User）             │
│  命令: config init --new    命令: auth login                 │
│  产出: app_id/app_secret    产出: 用户令牌（token）          │
│  站点: open.feishu.cn       站点: accounts.feishu.cn         │
│  =「这个 CLI 应用是谁建的」  =「应用能以谁的身份访问资源」      │
└─────────────────────────────────────────────────────────────┘
                              │
              ┌───────────────┴───────────────┐
              ▼                               ▼
        业务操作全部以用户身份执行         实际能否读到某篇文档/文件
        （所有命令固定 --as user）         由“三层权限”共同决定（见 §4）
```

- **① 应用层**：告诉飞书“你是谁的应用”。每个使用 LarkReader 的开发者/用户在自己的机器上跑一次 `config init --new`，创建属于自己的自建应用（形如 `cli_xxx`），凭据存在 `~/.lark-cli/config.json`。
- **② 用户层**：告诉飞书“这个应用以谁的身份取数据”。用户在本机完成一次 `auth login`，令牌由 lark-cli 托管。
- 两者**互不依赖**：配置了应用不等于已登录；已登录也不代表这台机器配置过应用。所以 UI 的环境体检把两者**并行**检测。

---

## 2. 两个流程分别做了什么、为什么不长一样

### 2.1 `config init --new` = 创建应用（开发者动作）

| 项 | 说明 |
|---|---|
| 实际命令 | `lark-cli config init --new --brand feishu --lang zh` |
| 打开页面 | `open.feishu.cn/page/cli?user_code=…`（**开放平台**） |
| 页面性质 | “开发者确认创建应用”向导 |
| 需要什么 | 扫码 = 登录开放平台的**开发者身份**，然后确认创建这个 app |
| 是否有权限勾选 | **没有**。它不把任何文档/文件数据授权给应用，只是“建一个 app” |
| 产物 | `app_id` / `app_secret`，写入本机 `~/.lark-cli/config.json`，**没有 token**（所以命令结束仍是未登录） |

> 这就是“点一下就成功、却没有让我点权限”的原因——你确认的是「创建应用」，不是「允许访问我的数据」。

### 2.2 `auth login` = 用户授权（资源动作）

| 项 | 说明 |
|---|---|
| 实际命令 | `lark-cli auth login --scope <LOGIN_SCOPES>`（只读申请清单，见 §4.1，与 `lark.rs::LOGIN_SCOPES` 保持一致） |
| 打开页面 | `accounts.feishu.cn/oauth/v1/device/verify`（**账号授权**） |
| 页面性质 | OAuth 设备码授权页 |
| 需要什么 | 登录飞书账号并**同意应用请求的权限范围** |
| 是否有权限勾选 | **有**。这里才会列出应用申请访问的权限类目 |
| 产物 | 用户令牌，由 lark-cli 托管；之后业务命令都以该用户身份执行 |

### 2.3 域名判据（快速区分你看到的是哪一步）

| 域名 | 归属 | 会出现权限勾选吗 |
|---|---|---|
| `open.feishu.cn/…` | 开发者后台 / 创建应用 / 配置权限 | 不会（不含数据授权） |
| `accounts.feishu.cn/…` | 用户授权页（OAuth） | 会 |

---

## 3. 设备码登录流程（本项目实现细节）

完整时序（`src-tauri` 侧）：

1. 前端调 `start_login` → 后端执行
   `auth login --scope <LOGIN_SCOPES> --no-wait --json`
2. 解析返回的 `{ device_code, verification_url }`，前端**自动用隔离浏览器打开授权页**，
   并**同时展示二维码**（后端 `qr_svg` 纯本地渲染 SVG，不联网、不写临时文件）。
   打开动作只负责"带上链接"，扫码登录与点「开通并授权」由用户完成（见 §3.2）。
   后端代码中的兜底默认 URL：`https://accounts.feishu.cn/oauth/v1/device/verify`。
3. 用户在隔离浏览器里完成授权：若显示登录页，先用手机（豆包 / 飞书）**扫码登录**，
   再点「开通并授权」；不方便用电脑时可改用面板上的二维码。
4. 前端拿 `device_code` 调 `complete_login` → 后端执行
   `auth login --device-code <code>`，**单次阻塞**等待（最长约 10 分钟，后端超时上限 620s，略大于 lark-cli 内部上限，避免临界误杀）。
5. 后端再跑 `whoami` 校验：`identity == "user"` 且 `token_status ∈ {ready, needs_refresh}` → 判定登录成功。

### 3.1 本项目踩过的坑（重要，勿重蹈）

| 坑 | 后果 | 对策 |
|---|---|---|
| **浏览器状态异常**（脏 cookie/旧会话/扩展拦截） | 授权页正常显示但"开通并授权"点击**静默失败**，服务端始终 authorization_pending | **第一时间换浏览器/无痕窗口复测**，再排查其他变量（2026-09-05 排查数小时的最终根因，见 LOGIN_ISSUE_20260905.md） |
| 用 `--domain` 登录 | domain 是大类目，捆绑申请 95+ 个权限（大量写权限） | 用显式最小 `--scope` 清单（§4.1）；`--recommend` 在 1.0.93 上实测几乎无效（101→95），勿依赖 |
| 手动在开放平台控制台创建"裸"应用 | 应用无配置/未发布，授权可能静默失败 | 永远走 `config init --new` 向导创建（勾选"自动完成所有配置"，权限/发布一步到位） |
| 用 3 秒轮询反复查登录状态 | 每重启一次 `auth login` 就作废上一轮 device code，永远授权不成功 | 改为**单次阻塞等待**授权（提交 ef6e7bd） |
| 并发发起两个 `auth login --device-code` | 后一个会作废前一个的 code | 串行化，禁止并发/重启 |
| 把阻塞式命令放进 IPC 串行队列 | 卡死其他调用 | 登录放独立线程 |
| 工具链里残留 `HERMES_HOME` / `OPENCLAW_HOME` / `LARK_CHANNEL` 环境变量 | 污染 lark-cli 行为（报 `hermes context detected but lark-cli is not bound to it`，是**配置错误不是权限错误**） | 每次构造子进程时 `env_remove` 这三个变量；Windows 用户级环境变量重装应用也不会清除 |

### 3.2 为什么用「隔离浏览器 + 二维码」（2026-10-08 ~ 10-09 实测，勿改回）

**三种环境的实测对照**（同一链接、同一设备码）：

| 环境 | 现象 |
|---|---|
| 用户**日常浏览器**（有登录态、有扩展、走代理） | 授权页能正常打开、14 项权限也列得出来，但点「开通并授权」**毫无反应**（无报错、连"请先同意"都不弹） |
| **手机**任意浏览器（无该账号登录态） | 直接提示"链接失效"——拿不到登录态，不是权限问题 |
| **独立 profile 的干净实例**（`--user-data-dir=<专用目录>`、无扩展） | 先跳"扫码登录"（手机豆包/飞书扫码）→ 登录后同一流程继续 → 点授权**一次成功**，`auth login --device-code` 随即落盘 |

**结论**：卡点不在权限、不在代码，而在**浏览器环境**。因此创建应用向导页与登录授权页
统一改用 `isolated_browser::open_isolated`：以
`{config_dir}/LarkReader/auth-browser-profile/<chrome|edge>` 为独立 profile 拉起系统浏览器，
**自动打开 + 自动带上链接**，后续扫码登录与点授权仍由用户完成。profile 常驻是刻意的——
首次扫码后，后续授权不必再扫。

**浏览器优先级：Chrome 优先、缺失才退 Edge（2026-10-09 用户要求，勿改回 Edge 优先）**
原实现是 Edge 优先，用户实测后指出"弹出的应当是我日常在用的 **Chrome** 干净实例"——弹出的窗口
与预期一致，才不会被误当成"应用打开了我的浏览器"。候选顺序固定为 Chrome（`Program Files` /
`Program Files (x86)` / `LocalAppData`）→ Edge（同三处），由单测
`chrome_comes_first_and_edge_is_fallback` 锁死；两者都不在时才退回系统默认浏览器并写 WARN 日志。
Chrome 与 Edge 的 profile 分两级子目录，**不共用同一份**（同为 Chromium 内核，共用会互相污染）。

**失败面收敛 + 全程留痕**：`open_isolated` 启动后等 1.2 秒自检——进程仍存活 = 新实例已起来；
子进程秒退 = Chromium 同 profile 单实例机制把请求**交接给已在运行的隔离实例**（页面已在那个窗口
打开）。两种都算成功，不会误报失败。每次都会写日志
`授权窗口已打开：<Chrome|Edge> pid=… handoff=… exe=… profile=…`，并把结果回给界面：
登录面板直接显示"已用 Chrome 的干净窗口打开授权页（独立窗口，没有你的书签与扩展）"。

**另外两条经验**：
- 登录流程**一次只能有一条**：每发起一次都会换新 device code，前一条链接随之作废（用户看到的"链接失效"多源于此）；等待期间 UI 必须提示"请勿重复发起"。
- 登录页是**豆包账号体系**（`accounts.feishu.cn/accounts/page/login`，`app_id=12`），手机端用豆包或飞书扫码都可以。

---

## 4. 权限体系：三层，缺一不可

业务命令（如读取某篇 wiki 文档）能否成功，由**三层独立条件**同时满足决定：

```
第 1 层  应用后台 scope（第 ① 层凭证 + 开发者后台配置）
         该自建应用是否开通了对应的 OpenAPI 权限点
         （用 `config init --new` 向导创建时自动完成，见 §3.1）

第 2 层  用户授权（第 ② 层凭证）
         用户是否在 accounts.feishu.cn 授权页点了同意
         （对应登录时申请的 LOGIN_SCOPES，见 §4.1）

第 3 层  资源允许该用户执行相应操作
         分享者可以允许在线预览，同时限制下载或导出原件
```

### 4.1 登录申请的权限（`LOGIN_SCOPES`，共 16 项）

| scope | 覆盖的业务命令 |
|---|---|
| `docx:document:readonly` / `docs:document.content:read` | 文档正文：`docs +fetch --as user`（Markdown） |
| `docs:document.media:download` | 文档图片预览和内嵌音视频原件下载 |
| `docs:permission.member:auth` | 下载内嵌音视频前查询当前账号的导出权限。这项权限只能查询，不能修改分享设置 |
| `board:whiteboard:node:read` | 读取画板节点和导出预览图 |
| `drive:file:download` / `drive:drive.metadata:readonly` | 云盘文件：`drive +preview --type source_file`（下载 Wiki 挂载的普通附件 zip/pdf/…；不能用 `drive +download`，见 §6） |
| `docs:document:export` | **电子表格导出**：`sheets +workbook-export`（2026-10-08 补，见下方 ⚠️） |
| `wiki:node:read` / `wiki:node:retrieve` / `wiki:space:retrieve` | 知识库结构：`wiki +node-get` / `wiki +node-list --page-all --as user` |
| `sheets:spreadsheet:read` | 电子表格读取：`sheets +workbook-info` / `+csv-get` 等 |
| `base:app:read` / `base:table:read` / `base:record:read` / `base:field:read` | 多维表格导出：`base +record-list` |

> ⚠️ **`sheets +workbook-export` 与其它导出不是同一套权限。** 它内部调用飞书
> **「创建导出任务」** API（`POST /open-apis/drive/v1/export_tasks`，可用
> `sheets +workbook-export --dry-run` 复现请求），该接口的「权限要求」是**导出云文档**：
> `docs:document:export` 与 `drive:export:readonly` **二者任选其一**。
> `sheets:spreadsheet:read` 只够读表格结构 / 数据，**不能**替代导出权限。
> 本清单取 `docs:document:export`（依据：本机实测 token `granted` 里有它、没有
> `drive:export:readonly`，而表格导出可用——它才是本项目已验证可行的那个）。
> 此前清单里只有 sheets 那条，唯独缺导出权限，导致**未额外开通该
> 权限点的应用表格导出必然失败**，报 `user lacks permission for the requested resource`；
> 而文档 / 图片 / 附件 / 多维表格都走非导出 API，因此不受影响——症状表现为「只有表格导不出」。
> 作者本机不失败，是因为早期 `auth login --domain docs drive wiki` 把该权限点批量开通到了
> 自己应用的后台（见 `LOGIN_ISSUE_20260905.md` §3.2），掩盖了这个缺陷。

登录时申请的权限与用户实际获得的权限可能不同。开发者本机可能已有额外授权，因此还应检查只授予旧版清单时的表现。升级软件不会改写旧令牌。

### 4.2 `LOGIN_SCOPES` 改动须知

- 代码位置：`src-tauri/src/lark.rs` 的 `LOGIN_SCOPES` 常量，唯一定义处。
- 新增 scope 必须是业务命令确实需要的，且保持纯只读（不含 write/create/delete）。
- **新增前先核对命令真实需要的权限，不要凭命令名推断**：`sheets +workbook-export` 名字里带 sheets，但它走的是 drive 的「创建导出任务」API，需要的是 `docs:document:export`（等价 `drive:export:readonly`），而不是 `sheets:spreadsheet:read`。2026-10-08 的「表格导出失败」故障即源于这一处误判。
- 改完需重新登录（旧 token 不会自动获得新 scope；向导创建的应用因后台已开通，通常无需重开权限点）。

### 4.3 登录申请方式

首次引导和「飞书终端」都使用 `auth login --scope <LOGIN_SCOPES>`。这份清单只申请应用实际用到的权限。不要为了排查单项权限，改用 `--domain` 批量申请整个类别的读写权限。

### 4.4 核对当前登录授权

在「飞书终端」查看授权范围，或在同一台电脑上执行下面的只读检查。

```powershell
lark-cli auth check --scope "docs:document.media:download docs:permission.member:auth" --json
```

`granted` 列出本次检查中已有的授权，`missing` 列出缺少的授权。这条命令无法判断某个具体分享文件是否允许下载。

### 4.5 缺少授权时怎么处理

1. 确认当前飞书账号、所用应用与打开文档时一致。应用管理员在飞书开放平台的「权限管理」里核对缺项，按平台要求开通并发布。
2. 已有用户在「飞书终端」选择「清除并重新登录」，按提示重新授权。请确认清除的是当前要使用的账号。
3. 先用自己上传、允许下载的短视频测试，再用同一账号尝试目标分享文档。若只有分享文档被拒，请核对该文档及其附件的下载设置。

### 4.6 授权范围巡检与缺项修复入口（v0.2.2 起）

登录成功后，环境体检会额外执行一次 **`lark-cli auth check --scope <LOGIN_SCOPES> --json`**
（`lark.rs::check_scopes` → `models::ScopeCheck`），把「导出时才会撞上的缺权限」提前到体检阶段。
UI 上是飞书终端页「授权范围」行 + 账号卡提示：

| state | 判定依据 | 界面 | 是否拦截导出 |
|---|---|---|---|
| `ok` | 已授予清单覆盖申请项，或命令自报通过 | 绿 | 否 |
| `limited` | 仅缺 `docs:permission.member:auth` | 黄，提示补授权 | 否 |
| `missing` | 拿到**确切缺项证据**（已授予清单逐项比对，或响应里的 `missing_scopes`） | 红 + 「清除并重新登录」按钮 | **是**（工作台导出前 + 后端任务启动双重门禁） |
| `unknown` | 无法判定（命令失败 / 输出结构不认识） | 黄，仅提示 | 否 |
| `skipped` | 前置未满足（如未登录） | 黄 | 否 |

**保守判定是刻意的**：`unknown` / `skipped` 一律放行——巡检是辅助手段，不该把用户挡在功能外面；
只有确认缺少必需权限才拦截，且拦截文案会列出缺哪几项。

**别人分享的文档可以打开，但视频提示下载失败**

v0.5.0 的报错会把多种拒绝原因合并，提示中的 `docs:document.media:download` 不能证明实际缺少这一项。
[飞书 CLI 1.0.93 的下载逻辑](https://github.com/larksuite/cli/blob/v1.0.93/shortcuts/doc/doc_media_download.go#L76-L90) 会先检查当前用户能否导出该文件，再下载音视频原件。查询权限属于条件权限。CLI 遇到部分授权错误时仍会尝试下载，明确查到无权导出时则停止。

- 遇到 `99991672` 时，请管理员核对应用的权限配置。遇到 `99991676` 或 `99991679` 时，检查当前用户授权，按提示重新登录。
- 如果提示当前账号无权导出原件，请分享者核对文件和文档的下载设置。补授权无法改变分享者的设置。
- 仅看到 HTTP 403 时，请先看「飞书终端 → 授权范围」，再核对文件权限。反馈时可提供错误码和 log_id，请勿粘贴登录令牌。

「清除登录态并重新登录」会先调用 `auth logout`，再用最新版 `LOGIN_SCOPES` 发起设备码授权。已下载的文件会保留。

---

### 4.7 只读文档为什么也能导出（降级路径，2026-10-09 实测）

官方「导出任务」接口（`POST /open-apis/drive/v1/export_tasks`）除了应用授权，还要求
**文档本身允许导出 / 下载**：只读协作者会被拒 `1069902 permission_denied`——而"只能读、
不能导出"恰恰是本工具最典型的用户场景，所以不能只依赖官方导出。

`lark.rs::sheets_export_controlled` 因此做了**自动降级**：

| 顺序 | 路径 | 产物 | 何时用 |
|---|---|---|---|
| ① | `sheets +workbook-export`（导出任务接口） | 官方 xlsx（含样式 / 合并 / 图表） | 默认；有导出权限时 |
| ② | `+workbook-info` 取子表清单 → 逐表 `+csv-get` 读数据 → 本地拼 xlsx（`rust_xlsxwriter`） | 本地生成的 xlsx（**只有值**，公式落为计算结果） | ① 报 `1069902` / `permission_denied` 时自动切换 |

- **⚠️ `--include-row-prefix` 是布尔 flag（2026-10-09 踩到的严重坑）**：`+csv-get` 该参数默认
  `true`。代码里曾写成 `--include-row-prefix false`（两个参数）→ lark-cli 判为位置参数并直接报错
  `positional arguments are not supported (got ["false"])`，**整条降级路径全部失败**；改成
  `--include-row-prefix=false` 虽能跑通，但 CLI 会在每行前留一个**空格**当占位（` 姓名,…`），
  空行变成 `" "` 被写进首列。最终方案：**不传该 flag**（保留 `[row=N] ` 前缀），
  由 `strip_row_annotations` 精确剥离。
- **「表格导出为纯数据」开关（v0.2.3 起）**：`sheets_export_controlled` 新增 `SheetExportMode`；
  默认 `Official` 走 ①，用户开启设置里的开关后走 `PureData` —— **跳过 ① 直接走 ②**。
  为什么需要它：官方 xlsx 里公式单元格**只有公式、没有缓存值**（`<f>E2*12</f>` 而无
  `<v>148148.04</v>`），Excel / WPS / 飞书打开会自行算出结果，但 pandas 这类不执行公式的程序
  读到的是空。要"文件里就是值"就开这个开关（代价：丢样式 / 合并 / 图表）。
- **只有权限类错误才降级**：网络故障、限频、token 过期照旧原样报错，不拿降级把真实问题盖住。
- 实测：E2E 测试库里那张**只读**的「员工花名册」→ ① 报 `1069902`，② 产出 5719 字节 xlsx，
  内容是完整的（姓名 / 部门 / 工号 / 入职日期 + 公式计算结果）。
- 端到端复现：`cd src-tauri && cargo test --lib sheets_read_fallback -- --ignored --nocapture`
  （需本机已 `auth login`；该用例默认 `#[ignore]`，不进 CI）。
- **验证方式（2026-10-09）**：清空本机登录态后**用一个全新账号**重跑全量下载——该账号**不是**测试知识库的
  所有者，对该库只有只读权限（`wiki +member-list` 直接 `131006` 拒绝），结果 **38/38 全成功**，
  其中那张只读表格走的就是本节的降级路径。这说明该修复**不依赖账号身份**，与"只看得到、导不出去"的
  真实用户场景一致。（对比：2026-09-05 那次 e2e 之所以能导出，是因为当时用的账号就是该库的所有者。）

---

## 5. 登录状态与判定（UI 显示的依据）

`whoami` 返回字段（后端 `WhoamiResponse`）：

| 字段 | 取值 | 含义 |
|---|---|---|
| `identity` | `user` / `bot` / 空 | 本应用业务全部走 **`user`**（所有命令 `--as user`） |
| `tokenStatus` | `ready` / `needs_refresh` / `none` | 令牌可用 / 需要刷新（仍视为有效）/ 未登录 |
| `onBehalfOf.userName` | 用户名 | 头像、欢迎语展示 |

环境体检 `check_env` 并行检测两项并给出四个独立状态：

| 状态 | 来源 | 含义 |
|---|---|---|
| `app_configured` | `config show` 成功 | 本机已配置飞书应用 |
| `logged_in` | `whoami`：user 且 ready/needs_refresh | 用户已授权登录 |
| `token_status` | `whoami` | none = 未登录 |
| `scope_check` | `auth check --scope <LOGIN_SCOPES>`（仅登录后执行） | 授权范围巡检结果，见 §4.6 |
| `check_errors` | 检测过程异常 | 分别报告，不互相掩盖 |

登出：`auth logout --json` → 清除 lark-cli 保存的令牌 → 再次体检即回到未登录。登出/切号前应提示用户：**后续任务需要重新授权**。

---

## 6. 本项目实证过的真实报错与处理（排查手册）

| 报错/现象 | 原因 | 本项目处理 |
|---|---|---|
| `current identity does not have export permission for this Drive file` | `drive +download` 对 zip/pdf 等非可导出类型不适用 | 改用 `drive +preview --type source_file` 直接取原文件（代码注释明示） |
| 授权页不弹 / device code 失效 | 轮询或并发重启了 `auth login` | 单次阻塞 + 串行（§3.1） |
| `unsafe output path` | lark-cli 1.0.93 写类命令有输出路径白名单 | 把子进程 cwd 设为输出目录所在目录，使该目录成为白名单内当前目录 |
| `user lacks permission for the requested resource`（**只有表格导出失败**、其它类型正常时） | 这类报错有两层，看**错误码**区分：`99991679` = 缺 scope（应用授权层，见 §4.1 ⚠️）；**`1069902` = 文档级**不允许导出/下载或该账号只有阅读权限；`1063002` = 连文档权限设置都无权读（非所有者） | `99991679` → 补 scope 后重新登录；`1069902` → 让文档所有者放开「可导出/下载」，或改用有权限的账号（**与 scope 无关，补权限无效**）；`1063002` → 换所有者账号。应用已把错误码与 `log_id` 一并透出（2026-10-09 实测补充） |
| 授权成功但业务请求失败（scope 缺失类报错） | 应用后台未开通对应权限点 | 回开放平台补权限点 → 重新登录（新 token 才带新 scope）；报错文案已透出 lark-cli 返回的 `missing_scopes` / `console_url` |
| 体检「授权范围」标红、导出被拦下 | 令牌缺必需 scope：改过 `LOGIN_SCOPES` 后没重新登录，或应用后台未开通对应权限点 | 点该行「清除并重新登录」（§4.6，先删旧令牌再重登）；仍缺 → 回后台补权限点后重登 |
| 输出夹带日志行导致 JSON 解析失败 | 命令 stdout 可能混入日志 | 统一先 `extract_json` 再解析 |

---

## 7. 安全边界（本项目刻意不做的事）

- 后端**不保存飞书密码**。
- 后端**不自行维护 token**：令牌由 lark-cli 统一托管。
- 令牌只在本机用于代表用户身份访问飞书，**不通过网络发送给任何第三方**；导出只是把用户有权限看到的文档原样落盘到用户本地目录。
- 每次调用 lark-cli 都清除可能注入的工具环境变量（HERMES_HOME 等）。
- 后端对输出路径做白名单/真实可写校验与词法展开，避免路径穿越与 Windows 路径不一致问题。

---

## 8. 快查对照表

| 你看到的页面 | 域名 | 是什么 | 要不要点权限 |
|---|---|---|---|
| CLI 二维码/链接 + “应用配置成功” | `open.feishu.cn/page/cli` | 创建自建应用 | 否 |
| “请打开链接完成授权 / 设备码” | `accounts.feishu.cn` | 用户 OAuth 授权 | 是 |
| 环境卡显示“未配置应用” | — | 本机没跑过 `config init` | — |
| 环境卡显示“未登录” | — | 本机没跑过 `auth login` | — |

相关命令速记：

| 目标 | 终端命令 / UI 入口 |
|---|---|
| 创建应用（每机一次） | UI「一键自动创建」= 后台 `config init --new` |
| 登录授权 | UI「开始登录」= `auth login --scope <LOGIN_SCOPES>`（覆盖全部业务命令的只读清单） |
| 查状态 | 环境体检 = `config show` + `whoami` |
| 退出登录 | UI「退出登录」= `auth logout` |
