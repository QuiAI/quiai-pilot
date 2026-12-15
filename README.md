# quiteer-pilot

`qpilot` 是给 Coding Harness 按需调用的本地 Web 和桌面应用验收工具。一个 Rust 二进制同时承担 CLI 和 Daemon，直接连接原生 CDP。无需 Node.js、Playwright 或浏览器驱动。嵌入二进制的短脚本只在目标页面的 JavaScript 上下文中运行。

## 安装和首次验收

使用当前稳定版 Rust 和本机 Chrome、Chromium 或 Edge。先启动要验收的 Web 服务。以下命令中的 SID 替换为首条输出的 sessionId。

```sh
cargo install --path . --locked
qpilot launch --url http://127.0.0.1:3000 --json
qpilot inspect --session SID --query Save --json
echo '[{"action":"click","locator":"@e1"},{"action":"assertText","text":"Saved"},{"action":"assertNoErrors"}]' | qpilot run --session SID --stdin --json
qpilot close --session SID --json
```

Harness 使用说明见 [SKILL.md](SKILL.md)。每次调用只向 stdout 写一行 JSON。退出码 0 表示通过，1 表示步骤或断言失败，2 表示参数、会话或连接错误。单次 CDP 调用超时（15 秒）在 run 中按步骤失败处理，连接断开则返回 2。计划执行到首个失败步骤即停止，报告包含各步 action、ms、ok，失败时附 error 和可用的 screenshot 路径。

## 启动和感知

- `launch --url URL` 使用独立临时用户目录，默认 `--headless`，可选 `--headed`。先连接空白页，启用监听和 IPC 脚本后再导航。
- `launch --app /path/to/executable` 或 `launch --cmd "electron ."` 默认追加 `--remote-debugging-port=端口`，同时设置 `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS` 和 `QPILOT_CDP_PORT`，采集 stdout、stderr。cmd 按 shell 引号规则拆分，不运行管道或 shell 展开。Windows 路径优先用 app。使用前台进程，普通 HTTP 服务配合 --url。应用需要实际提供 CDP，Tauri 主要适用于 Windows WebView2，WKWebView 和 WebKitGTK 不提供 Chromium CDP。
- 包装命令可指定传参位置。例如 `qpilot launch --cmd "npm run dev -- --remote-debugging-port={port}"` 会替换占位符，且不再追加参数。若程序读取 WebView2 参数或端口环境变量，可用 `qpilot launch --cmd "cargo tauri dev" --port-env-only`。两种模式互斥，启动的应用仍须在该端口提供 CDP。
- `attach --port PORT` 只连接本机已有目标，不接管原进程或其日志。launch 和 attach 返回 sessionId、cdpPort 和 targets 数组，条目为 id、title、url。
- inspect 和 run 可加 `--target ID`，默认选择首个页面。inspect 从 AX 树筛选可见交互控件，按角色、可访问名称忽略大小写过滤。每次最多 20 项，more 为 true 时用 --query 缩小范围。句柄属于该页面最近一次检查，文档切换后失效。
- `close --session SID` 释放指定会话，`close --all` 释放同一 Daemon 的全部会话。托管程序用 Unix 进程组或 Windows Job Object 回收，主动脱离进程组的外部服务不受管理。

## 计划格式

`qpilot run --session SID plan.json --json` 或 `--stdin`。输入为非空 JSON 数组，在执行前整批校验。每项必填 action，可选 timeoutMs（默认 5000，范围 1 到 120000）。条件未满足时轮询。定位和文本检索主要面向主文档。locator 取以下任一种，建议唯一定位。

```json
["@e1", {"testid":"save"}, {"role":"button","name":"Save"}, {"text":"保存"}, {"css":"#save"}]
```

testid 匹配 data-testid，role 和 name 精确匹配。文本、URL、body 与 contains 均按区分大小写的子串匹配。

| action | 其他字段及含义 |
| --- | --- |
| navigate | url 为 HTTP(S) 地址，等待文档加载 |
| click、hover、assertVisible | locator |
| fill、select | locator、value。fill 传空字符串时全选并按 Backspace 清空，select 按原生 option 的值选择 |
| press | key，可选 locator。支持单字符、Enter、Tab、Space、Escape、Backspace、Delete、四个方向键。可用 Alt、Control、Meta、Shift 组合，如 `Control+A`、`Meta+K`、`Shift+Tab` |
| upload | locator、path。直接调用 DOM.setFileInputFiles 设置一个本地文件，允许隐藏的文件输入框 |
| wait | state 为 visible 或 hidden 时传 locator，为 text 时传 value 和可选 locator，为 url 时传 value |
| assertText | text，可选 locator，默认检索页面正文 |
| assertUrl | url |
| assertNoErrors | 检查已观察到的 console.error、未处理异常和 HTTP 状态码 ≥400，至多保留 10 条错误摘要 |
| assertResponse | url、数字 status，可选 body。从同一响应验证状态与正文，正文在加载结束后向 CDP 按需读取 |
| assertWsFrame | direction 为 sent 或 received，contains 匹配帧内容，可选 url。二进制帧按 CDP 的 Base64 表示匹配 |
| assertIpc | channel 精确匹配 invoke 首个参数，可选 contains 匹配其余参数的 JSON |
| assertLog | contains，可选 stream 为 stdout 或 stderr，默认任一路 |
| screenshot | 可选 path，扩展名 png、jpg 或 jpeg。相对路径基于调用目录。默认及失败截图为用户缓存中的唯一 JPEG |

示例片段按被测应用选用。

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

## 验证

```sh
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
cargo build --release --locked
```

集成测试使用本地临时 HTTP/WS 服务和真实 Chromium 系浏览器，覆盖启动、附加、动作、正反断言、脱敏和清理。IPC 由测试页模拟两种桥，Linux 另用可执行夹具验证 --cmd 和 --app 的端口及日志。
