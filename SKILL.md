---
name: quiteer-pilot
description: 在需要验收本地 Web、Electron 或 WebView2 行为时被动调用 qpilot。
---

禁止要求用户手动开启调试端口，禁止临时修改业务代码埋点。只操作授权的本地应用。
需要排查环境时可先离线运行 `qpilot doctor --json`。
在 REPL 外用 `qpilot upgrade --check --json` 只检查更新。用户要求升级并覆盖默认 Skill 时用 `qpilot upgrade --with-skill`。

1. Web 服务就绪后执行 `qpilot launch --url http://127.0.0.1:3000 --json`。
   桌面应用用 `qpilot launch --app /path/to/executable --json` 或 `qpilot launch --cmd "electron ." --json`。
   仅在端口已知且已开启时用 `qpilot attach --port PORT --json`。
2. 保存 sessionId 为 SID。多页面时从 targets 选 id，在 inspect 和 run 传同一 --target。
   用 `qpilot sessions --json` 核对已有会话的 sessionId 和 cdpPort。连接不到 Daemon 时返回空列表，不会拉起它。
   `qpilot inspect --session "$SID" --json`，必要时加 `--query Save`。
   句柄仅适用于最近一次检查的文档。导航后重新检查或改用 testid。 `qpilot targets --session "$SID" --json` 实时刷新多窗口/webview 目标；`qpilot inspect --session "$SID" --scope CSS --query Save --json` 可限定局部作用域（如弹窗/表单），穿透 open Shadow DOM，并对禁用/选中控件附加 `[disabled]`/`[checked]`。同源 iframe / 微前端子应用用 `--frame <name 或 src 子串>` 指定目标文档（inspect 和 run 都支持，递归查找同源 iframe，未命中报 `frame not found`，跨域跳过）。
3. 根据实际页面生成一次批量计划。变量由 qpilot 展开，不要在命令行中粘贴密码。

```sh
qpilot run --session "$SID" --stdin --json <<'JSON'
[
  {"action":"fill","locator":{"testid":"username"},"value":"${TEST_USER}"},
  {"action":"click","locator":{"role":"button","name":"Save"}},
  {"action":"assertResponse","url":"/api/save","status":200},
  {"action":"assertText","text":"Saved","timeoutMs":5000},
  {"action":"assertNoErrors"}
]
JSON
```

   `select` 用 `value` 精确匹配非禁用选项的值，未命中再精确匹配去掉首尾空白的可见文本或标签。
   `upload` 传单文件 `path` 或非空数组 `paths`，二选一。上传多个文件需支持 `multiple`。相对路径以调用目录为准，所有文件都必须存在。
   需连续多轮探索式决策时，使用 `qpilot repl` 保持单一 Daemon 长连接，每行输入一条 NDJSON（如 `{"args":["inspect","--session","SID"]}` 或 `{"args":["run","--session","SID"],"steps":[...]}`），消除反复拉起进程开销。
   
4. 按需用 assertWsFrame、assertIpc 或 assertLog，字段见 README.md。外部遥测可用 `qpilot events` 或 `QPILOT_EVENT_SINK=host:port` 推送 `qpilot.event.v1` NDJSON，示例见 `examples/satellite-telemetry.py`。
   使用条件等待，不加固定延时。退出码 0 通过，1 查失败步骤和截图，2 查参数或连接。
   截图可能含敏感信息，默认只报告路径。不要回显环境变量和原始日志。 按需使用 `handleDialog`（接管 `alert`/`confirm`/`prompt`）、`assertDownload`（校验下载文件），以及 `qpilot logs --session "$SID" --tail 50 --json`（读取脱敏日志）；失败步骤报告自带 `url`、`recentErrors` 与 `screenshot`。
5. 无论成功失败，在 finally 中执行 `qpilot close --session "$SID" --json`，保留原验收退出码。
   只关闭本任务的会话。不要在共享环境使用 close --all。
