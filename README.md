# quiteer-pilot

`qpilot` 是给 Coding Harness 按需调用的本地 Web 和桌面应用验收工具。一个 Rust 二进制同时承担 CLI 和 Daemon，直接连接原生 CDP。无需 Node.js、Playwright 或浏览器驱动。嵌入二进制的短脚本只在目标页面的 JavaScript 上下文中运行。

## 性能表现

`qpilot` 以纯 Rust 单二进制直连原生 CDP，无 Node.js 或 Playwright 运行时开销。在本地 3 轮基准测试中（Windows x64 Release，50 次连续交互 = 20 点击 + 20 文本断言 + 10 错误检查）：

![qpilot v0.4.0 性能基准](docs/benchmark-v04.svg)

| 指标 | v0.4.0 中位数 | 说明 |
| --- | ---: | --- |
| 50 动作 `qpilot repl` 长连接 | **331.7 ms** | 均摊 **6.6 ms / 步**，比逐条 CLI（714.7 ms）快 **2.15×** |
| 50 动作单批 `qpilot run` | **341.1 ms** | 批末统一释放句柄，确定性回归首选 |
| 50 动作 `repl` + `events` 卫星监听 | **356.9 ms** | 挂接实时脱敏事件流每步仅增 **~0.5 ms** |
| `inspect --scope` / `--query` | **13.6 / 16.5 ms** | 单次页面 JS 评估，支持 open Shadow DOM 与同源 `iframe` |
| 冷启动至可操作 (`launch --url`) | **449.2 ms** | 独立临时 profile，免手工开调试端口 |

完整测试方法、原始数据与架构优化拆解见 [BENCHMARK.md](BENCHMARK.md)。

## 安装

### 预编译版

从 [GitHub Releases](https://github.com/TaiAiAc/quiteer-pilot/releases/latest) 安装最新稳定版，无需克隆项目或安装 Rust。命令会执行仓库中的脚本，可先查看 [install.sh](scripts/install.sh) 和 [install.ps1](scripts/install.ps1)。脚本按平台下载归档并校验 SHA256SUMS.txt，校验失败时保留原安装。

**Linux x86_64（glibc）、macOS Apple Silicon 和 Intel**

```sh
curl -fsSL https://raw.githubusercontent.com/TaiAiAc/quiteer-pilot/main/scripts/install.sh | sh
```

默认安装到 `~/.local/bin/qpilot`。如果当前 shell 找不到命令，在 shell 配置中加入 `export PATH="$HOME/.local/bin:$PATH"` 并重新打开终端。

**Windows x64 PowerShell**

```powershell
irm https://raw.githubusercontent.com/TaiAiAc/quiteer-pilot/main/scripts/install.ps1 | iex
```

默认安装到 `%LOCALAPPDATA%\Programs\qpilot` 并加入用户 PATH。两套脚本均可用环境变量 `QPILOT_INSTALL_DIR` 指定目录，指定后自行配置 PATH。离线安装时把对应归档和 SHA256SUMS.txt 放在同一目录，设置 `QPILOT_RELEASE_DIR` 指向该目录后运行本地脚本。

运行 `qpilot upgrade --check --json` 只检查最新正式版，运行 `qpilot upgrade --with-skill` 原地升级并覆盖默认目录的 Skill，已是最新版时也会刷新 Skill。二进制已替换但 Skill 刷新失败时仍以退出码 2 返回 `ok:false`，同时带 `upgraded:true`、`installedVersion` 和 `stage:"skill"`，可只重试 Skill。

### 使用 Cargo

已安装稳定版 Rust 时，可从 GitHub 全局安装。

```sh
cargo install --git https://github.com/TaiAiAc/quiteer-pilot --locked
```

在源码目录执行 `cargo install --path . --locked` 也可安装。

### 接入 Harness

```sh
qpilot skill
qpilot install-skill
qpilot install-skill --dir "$HOME/.claude/skills/quiteer-pilot"
```

第一条打印内置说明书，第二条安装到 Codex 的 `~/.agents/skills/quiteer-pilot/SKILL.md`，第三条用于 Claude Code。`--dir` 指定直接存放 SKILL.md 的目录。重复安装内容相同的文件不会改写，覆盖不同内容需显式传 `--force`。这些命令离线运行，不会启动 Daemon。使用 `qpilot skill --json` 可读取结构化结果。

## 首次验收

确保本机有 Chrome、Chromium 或 Edge，先启动要验收的 Web 服务。以下命令中的 SID 替换为首条输出的 sessionId。

```sh
qpilot launch --url http://127.0.0.1:3000 --json
qpilot sessions --json
qpilot inspect --session SID --query Save --json
echo '[{"action":"click","locator":"@e1"},{"action":"assertText","text":"Saved"},{"action":"assertNoErrors"}]' | qpilot run --session SID --stdin --json
qpilot close --session SID --json
```

Harness 使用说明见 [SKILL.md](SKILL.md)。除 `qpilot skill` 的 Markdown 输出外，操作命令向 stdout 写一行 JSON。退出码 0 表示通过，1 表示步骤或断言失败，2 表示参数、会话或连接错误。单次 CDP 调用超时（15 秒）在 run 中按步骤失败处理，连接断开则返回 2。计划执行到首个失败步骤即停止，报告包含各步 action、ms、ok，失败时除 `error` 和可用的 `screenshot` 路径外，还自动附带脱敏后的当前 `url` 与最近最多 3 条 `recentErrors`。

## 启动和感知

- `qpilot targets --session SID --json` 实时刷新会话下所有活跃 `page`/`webview` 目标；`qpilot logs --session SID [--stream stdout|stderr] [--tail 50] --json` 读取脱敏进程日志缓冲。
- `qpilot doctor --json` 免启动 Daemon 自检浏览器、版本、缓存目录、Daemon 状态与 `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS`。`QPILOT_BROWSER` 指向不存在的文件时 `browser` 为 null 且 `browserError` 给出原因；缓存不可用时返回 `cacheError`；`skillStatus` 为 `current`、`stale` 或 `missing`。
- `qpilot repl`：保持单条回环长连接，逐行读取 NDJSON（`{"args":[...],"steps":[...]}`）并逐行返回 JSON，适合 AI 边观察边决策的探索式操作。
- `qpilot events` 持续输出脱敏的 NDJSON 生命周期事件（schema `qpilot.event.v1`，包含 `session.opened`、`inspect.finished`、`run.finished`、`session.closed` 等）。设置 `QPILOT_EVENT_SINK=127.0.0.1:9400` 后 Daemon 也会把同样的事件推送到该 TCP 地址，供外部遥测卫星订阅。仓库附带零依赖示例 `examples/satellite-telemetry.py`：`python3 examples/satellite-telemetry.py 9400` 启动后，用 `QPILOT_EVENT_SINK=127.0.0.1:9400 qpilot launch ...` 即可实时聚合会话、检查、运行与失败计数。
- `launch --url URL` 使用独立临时用户目录，默认 `--headless`，可选 `--headed`。先连接空白页，启用监听和 IPC 脚本后再导航。
- `launch --app /path/to/executable` 或 `launch --cmd "electron ."` 默认追加 `--remote-debugging-port=端口`，同时设置 `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS` 和 `QPILOT_CDP_PORT`，采集 stdout、stderr。cmd 按 shell 引号规则拆分，不运行管道或 shell 展开。Windows 路径优先用 app。使用前台进程，普通 HTTP 服务配合 --url。应用需要实际提供 CDP，Tauri 主要适用于 Windows WebView2，WKWebView 和 WebKitGTK 不提供 Chromium CDP。
- 包装命令可指定传参位置。例如 `qpilot launch --cmd "npm run dev -- --remote-debugging-port={port}"` 会替换占位符，且不再追加参数。若程序读取 WebView2 参数或端口环境变量，可用 `qpilot launch --cmd "cargo tauri dev" --port-env-only`。两种模式互斥，启动的应用仍须在该端口提供 CDP。
- `attach --port PORT` 只连接本机已有目标，不接管原进程或其日志。launch 和 attach 返回 sessionId、cdpPort 和 targets 数组，条目为 id、title、url。
- `qpilot sessions --json` 列出当前 Daemon 持有的会话。`sessions` 数组按 `sessionId` 排序，每项仅含 `sessionId` 和 `cdpPort`。连接不到 Daemon 时返回 `{"ok":true,"sessions":[]}`，不会启动新进程。
- inspect 和 run 可加 `--target ID`，默认选择首个页面。inspect 通过单次页面 JS 评估筛选可见交互控件并穿透 open Shadow DOM，支持 `--query` 与 `--scope <css>` 局部限定，对禁用/选中控件按需附加 `[disabled]`/`[checked]` 标记（每次最多 20 项，more 为 true 时可用 `--query` 或 `--scope` 缩小范围）。句柄属于该页面最近一次检查，文档切换后失效。
- inspect 和 run 可加 `--frame <匹配值>` 穿透同源 `iframe` / 微前端子应用：按 `name` 或 `src` 子串递归查找同源 `iframe` 文档，不传时默认主文档，传入但未命中返回 `frame not found`。跨域 `iframe` 自动跳过。定位、断言与点击/悬停坐标换算（逐层累加 `frameElement` 的偏移和边框）都在目标文档内完成。只支持同源 `iframe`，跨进程 OOPIF 暂不支持。
- `close --session SID` 释放指定会话，`close --all` 释放同一 Daemon 的全部会话。托管程序用 Unix 进程组或 Windows Job Object 回收，主动脱离进程组的外部服务不受管理。

## 计划格式

`qpilot run --session SID plan.json --json` 或 `--stdin`。输入为非空 JSON 数组，在执行前整批校验。每项必填 action，可选 timeoutMs（默认 5000，范围 1 到 120000）。条件未满足时轮询。定位和文本检索面向主文档，传 `--frame <name 或 src>` 时改在匹配的同源 iframe 文档内进行。locator 取以下任一种，建议唯一定位。

```json
["@e1", {"testid":"save"}, {"role":"button","name":"Save"}, {"text":"保存"}, {"css":"#save"}]
```

testid 匹配 data-testid，role 和 name 精确匹配。文本定位、文本和 URL 断言、body 与 contains 均按区分大小写的子串匹配。`select` 使用精确匹配。

| action | 其他字段及含义 |
| --- | --- |
| navigate | url 为 HTTP(S) 地址，等待文档加载 |
| click、hover、assertVisible | locator |
| fill | locator、value。传空字符串时全选并按 Backspace 清空 |
| select | locator、value。对原生下拉框跳过带 disabled 的选项，先精确匹配 `option.value`，未命中再按文档顺序精确匹配 `option.text.trim()` 或 `option.label.trim()`。区分大小写，匹配后触发 input 和 change 事件 |
| press | key，可选 locator。支持单字符、Enter、Tab、Space、Escape、Backspace、Delete、四个方向键。可用 Alt、Control、Meta、Shift 组合，如 `Control+A`、`Meta+K`、`Shift+Tab` |
| upload | locator 加单文件 `path` 或非空数组 `paths`，二选一。每个路径都必须是非空字符串，且指向已有文件。相对路径以调用 qpilot 的工作目录为准。允许使用隐藏但启用的文件输入框 |
| wait | state 为 visible 或 hidden 时传 locator，为 text 时传 value 和可选 locator，为 url 时传 value |
| assertText | text，可选 locator，默认检索页面正文 |
| assertUrl | url |
| assertNoErrors | 检查已观察到的 console.error、未处理异常和 HTTP 状态码 ≥400，至多保留 10 条错误摘要 |
| assertResponse | url、数字 status，可选 body。从同一响应验证状态与正文，正文在加载结束后向 CDP 按需读取 |
| assertWsFrame | direction 为 sent 或 received，contains 匹配帧内容，可选 url。二进制帧按 CDP 的 Base64 表示匹配 |
| assertIpc | channel 精确匹配 invoke 首个参数，可选 contains 匹配其余参数的 JSON |
| assertLog | contains，可选 stream 为 stdout 或 stderr，默认任一路 |
| handleDialog | 可选 accept（默认 true）与 promptText。等待并接管 alert、confirm 或 prompt 原生弹窗 |
| assertDownload | 可选 filename、url 与 completed（默认 true）。按子串匹配建议文件名或下载地址，只认本次 `run` 开始后的下载；completed 时还要求实际收到非空内容，零字节导出直接报错 |
| screenshot | 可选 path，扩展名 png、jpg 或 jpeg。相对路径基于调用目录。默认及失败截图为用户缓存中的唯一 JPEG |

### 下拉选择和多文件上传

例如 `<option value="cn" label="中国">China</option>` 可用 `"cn"`、`"中国"` 或 `"China"` 选择，三种写法都使用 `value` 字段。上传多个文件时，目标输入框需支持 `multiple`。qpilot 先检查全部文件，再按数组顺序调用一次 `DOM.setFileInputFiles`。

```json
[
  {"action":"select","locator":{"css":"#country"},"value":"中国"},
  {"action":"upload","locator":{"css":"input[type=file][multiple]"},"paths":["docs/report.pdf","docs/summary.txt"]}
]
```

### 单文件上传和事件断言

以下示例按被测应用选用。

```json
[
  {"action":"upload","locator":{"css":"input[type=file]"},"path":"${TEST_FILE}"},
  {"action":"assertResponse","url":"/upload","status":201,"body":"accepted"},
  {"action":"assertWsFrame","direction":"received","url":"/events","contains":"complete"},
  {"action":"assertIpc","channel":"save-file","contains":"report"},
  {"action":"assertLog","stream":"stdout","contains":"saved"}
]
```

### 观察范围和隐私

- 响应、帧和 IPC 调用从连接该目标起各保留最近 256 条，跨 run 和导航累计，断言不消费记录。日志每路保留最近 256 个完整行，超过 16 KiB 的行丢弃。需要区分重复请求时使用唯一标记或新会话。响应体受 Chromium 缓存保留期限限制。
- Page.addScriptToEvaluateOnNewDocument 在新文档脚本前安装临时代理，现有页面也尝试即时安装。代理转发原调用，保留 this、返回值和异常。支持可写的 ipcRenderer、electron.ipcRenderer、electronAPI、__TAURI_INTERNALS__、__TAURI__.core、__TAURI__.tauri 等对象上的 invoke。对被冻结的普通桥对象，若其引用允许替换，会临时使用带 invoke 代理的冻结副本，引用身份会变化。无法追溯连接前的调用，也无法访问隔离世界、不可替换的只读桥或仅模块内部可见的函数。此时可用 assertLog 检查已有日志。不会自动重载已有页面或改写业务文件。
- 在调用 CLI 的环境中一次性展开 JSON 字符串里的 `${NAME}`。缺少变量返回 2。所有非空模板值及常见敏感环境变量的原文在日志和 JSON 摘要中脱敏。日志只在内存中匹配。不要把秘密写进命令参数或文件名。截图保留原始画面，编码或变形后的值无法保证脱敏。只运行可信计划。
- Daemon 监听 127.0.0.1 随机端口，临时令牌写入用户缓存下 quiteer-pilot/state.json。运行环境须允许回环 TCP 和创建子进程。首次调用前可设置 QPILOT_CACHE（独立私有目录）、QPILOT_BROWSER（浏览器路径）、QPILOT_IDLE_SECS（空闲秒数，默认 300）。仅在可信隔离环境中且 Chromium 自身沙箱不可用时才考虑 QPILOT_NO_SANDBOX=1。

### 同源 iframe 穿透

微前端（如 Wujie）通常在同一个页面内嵌同源 `iframe`。给 `inspect` 或 `run` 传 `--frame` 即可按 `name` 或 `src` 子串匹配目标文档，支持嵌套查找：

```sh
qpilot inspect --session SID --frame child --query Save --json
echo '[{"action":"fill","locator":{"testid":"frame-user"},"value":"Ada"},{"action":"click","locator":{"role":"button","name":"Save"}}]' | qpilot run --session SID --frame child --stdin --json
```

## 验证

```sh
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked -- --test-threads=1
cargo build --release --locked
```

集成测试使用本地临时 HTTP/WS 服务和真实 Chromium 系浏览器，覆盖启动、附加、动作、正反断言、脱敏和清理。IPC 由测试页模拟两种桥，Linux 另用可执行夹具验证 --cmd 和 --app 的端口及日志。

## 发布

推送与 Cargo.toml 版本一致的 `vX.Y.Z` 标签触发 [Release](.github/workflows/release.yml)。请勿提前在 GitHub 手动发布空版本，否则 Latest 下载链接会失效。流水线构建 Windows x64、Linux x64、macOS arm64 和 x64 的归档，逐平台执行安装测试，再将四个包和 SHA256SUMS.txt 上传到草稿，回读核对无误后才发布为 Latest。手动运行工作流或在 main 修改安装脚本、发布工作流只生成测试产物，不会创建正式版本。
