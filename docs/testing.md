# 客户端 API 测试

## 测试策略（lyco_dev：零信任 typed 边界 + 可注入 IO）

客户端 API（`switch-protocol` 的豆包 passport 登录）原本 URL 硬编码、状态机无测试。
本次重构为：

1. **纯解析函数**（零 IO，可单测）：
   - `parse_qrcode_response` — get_qrcode 响应 → (token, PNG)
   - `parse_check_response` — check_qrconnect → `QrConnectState { Pending | Confirmed | Expired }`
   - `urlencode` — 百分号编码
2. **可注入 base URL**：`DoubaoClientConfig { base, aid, user_agent }` +
   `doubao_qr_start_with(cfg)`，生产用 `doubao_qr_start()`（默认真实域名）。
3. **本地 mock HTTP server**（std `TcpListener`，零额外依赖）测完整链路。
4. **真机冒烟**（`#[ignore]`，不进 CI）验证真实 passport 可达。

## 测试清单（22 个）

| crate | 测试 | 覆盖 |
|---|---|---|
| switch-core | `Tool::parse/login_kind` | 工具别名 + 通道映射 |
| switch-protocol | `pkce_is_valid` | PKCE S256 verifier 格式 |
| | `qoder_urls_differ_by_realm` | Qoder CN/Global 授权 URL 差异 |
| | `parse_check_pending_states` | new/scanned/未知/error_code≠0 → Pending |
| | `parse_check_confirmed_with_redirect` | confirmed + redirect → Confirmed |
| | `parse_check_confirmed_without_redirect_is_pending` | 缺 redirect 不当成功（防无声失败） |
| | `parse_check_expired_states` | expired/过期 → Expired |
| | `parse_qrcode_response_ok` | token+PNG 提取 + QR 解码闭环 |
| | `parse_qrcode_response_missing_token_rejected` | 缺 token 拒绝 |
| | `parse_qrcode_response_bad_base64_rejected` | 坏 base64 拒绝 |
| | `urlencode_percent_encoding` | 百分号编码 + unreserved 字符 |
| | `doubao_client_full_login_flow` | **mock 完整链路**：start→pending→confirmed→cookie |
| | `doubao_client_pending_then_expired` | **mock**：scanned→expired 都 pending |
| | `doubao_client_csrf_empty_rejected` | **mock**：csrf 为空报错 |
| | `live_doubao_qr_start_smoke` (#[ignore]) | 真机 passport API + QR 解码 |
| switch-qrterm | `render_ascii_scannable_shape` | ASCII QR 矩阵正方形 |
| | `compact_render_produces_output` | 彩色半块渲染 |
| | `decode_doubao_qr_roundtrip` | 真机豆包 PNG → URL（zbarimg 交叉验证过） |
| | `empty_url_rejected` | 空 URL 拒绝 |
| lilyco-switch (crate switch-cli) | `client_cookie_saved_with_0600` | cookie 落盘 0600 + 内容正确 |

## 运行

```bash
cargo test --workspace                                    # 19 通过（真机 smoke 忽略）
cargo test -p switch-protocol live_doubao_qr_start_smoke -- --ignored --nocapture  # 真机冒烟
```

## 真机交叉验证（zbarimg）

终端 QR → PNG → zbarimg 反扫，三次全部还原真实 URL：

```
WorkBuddy  → https://www.workbuddy.cn/login?platform=workbuddy&state=...
Qoder      → https://qoder.com.cn/device/selectAccounts?challenge=...
豆包客户端  → https://www.doubao.com/flow-account/scan-login?...&token=...
```

## 真机对话 + 模型切换（客户端 API）

可重复脚本：`~/.local/share/lilyco-doubao/doubao2api-main/tests/test_client_api_replies.py`
（前置：`lwebai login --provider doubao` 产生已登录 cookie）。

```
$ .venv/bin/python tests/test_client_api_replies.py
sessionid=7466c4a7a058ad55... cookies=28
[OK] doubao (快速): '收到' conv=38457377730615042
[OK] doubao-pro (快速别名): '收到' conv=38457377743090946
[OK] doubao-think (思考): '2' conv=38457377721520642
[OK] doubao-expert (专家): '收到' conv=38457317548365570

模型切换（conversation_id 全不同）: OK
✅ 客户端 API 回复 + 模型切换全部通过
```

机制：`DoubaoChatClient.chat_completion(text, need_deep_think, model_item_key)`，
`need_deep_think` 0=快速/1=思考/3=专家 切豆包三模式；`model_item_key` 切第三方模型
（BuddySwitch `external.rs` `doubao_model_config` 同款）：

| 模型 | model_item_key |
|---|---|
| deepseek-v4-flash | `person-deepseek-v4-1-flash-261017` |
| deepseek-v4-pro | `person-deepseek-v4-pro-ga-260813` |
| kimi-k3.1-pro | `person-kimi-k3-1-pro-261111` |
| glm-5.3 | `person-glm-5-3-261111` |

实现：给 doubao2api client 加向后兼容的 `model_item_key` 参数（默认 None 不影响现有），
在 option 注入 `model_config` / `aggregate_params` / `conversation_init_ext` / `agent_mode`
四个字段（与 BuddySwitch 桌面网关请求完全一致）。SSE 实测服务端回显
`"model_item_key":"person-deepseek-v4-1-flash-261017"`；第三方模型回复带明显不同的
能力描述（文档/表格/PPT/飞书/浏览器 agent），普通豆包是 Seed 自述，可区分。
8 个 conversation_id 全不同 → 证明每次切换真正发起独立请求。

## 登录前提（重要）

- 豆包客户端 QR 登录**必须由手机豆包 App 扫码**（Linux 本机没有豆包 App，
  无法自扫）。终端会渲染二维码，用手机扫屏幕上的码并在手机确认。
- doubao2api 的 `/v1/session/qr-login` 是**全局单例**：CLI 和 admin 页
  （http://127.0.0.1:9090/admin 的"生成二维码"按钮）共用它。若同时操作，
  后 POST 的一方会 `cancel()` 掉前一方的登录，表现为"登录失败: 已取消"。
  因此 CLI 登录期间**不要碰 admin 页**。
- 登录成功后 cookie 注入 doubao2api 的 browser（BuddySwitch 模式：cookie
  留在服务端，CLI 不落盘），随后 `lilyco-switch gateway models` 可用。

## 本次修复（测试 + 真机驱动的真实 bug）

1. mock server 死锁（阻塞 `incoming()`）→ 改 nonblocking + poll。
2. mock HTTP `Content-Length` 因多余空行错位 → 显式拼头。
3. confirmed 的 redirect 可能是相对路径 → 生产代码拼接 base。
4. **v0.1.1 真机 bug（用户扫码成功却无提示）**：`parse_check_response` 旧实现
   要求 `redirect_url` 非空才算 confirmed；真机扫码成功后该字段为空，导致
   一直 Pending、CLI 只打印 `......` 不提示成功。按 `doubao2api/qr_login.py`
   语义修正：confirmed 本身即成功，redirect 可选；sessionid 由 check 响应
   Set-Cookie 或 redirect 补充；导出后校验 sessionid 存在否则明确报错。
   回归测试 `doubao_client_confirmed_no_redirect_with_cookie` +
   `parse_check_confirmed_without_redirect_is_success` 覆盖。

## v0.1.2 真机排查（关键根因）

CLI 改为委托 doubao2api `/v1/session/qr-login`（BuddySwitch 模式：QR 登录
外包给 doubao2api，cookie 留在它服务端）。真机反复"扫码成功却卡在 scanned"
经日志抓取定位到三个真实原因：

1. **缺 ttwid（根因）**：`doubao2api/qr_login.py::_get_csrf_token` 访问首页
   `https://www.doubao.com/` 时服务端返回 302（TLB 网关），参考实现的
   `_http_get` 默认不跟随重定向 → 拿不到 `ttwid`。无 ttwid 时手机扫码状态
   无法与 check_qrconnect 的 token 关联 → 轮询永远 `new`。
   **修复**：首页请求 `follow_redirects=True`（已同步到 switch-protocol
   自实现的 `doubao_qr_start_with`：先访问根路径拿 ttwid）。
   修复后真机 check 从 `new` 推进到 `scanned`（实测确认）。

2. **单例冲突**：CLI 与 admin 页"生成二维码"共用 doubao2api 全局登录实例，
   后 POST 会 cancel 前一个 → "登录失败: 已取消"。登录期间不要碰 admin 页。

3. **豆包风控 MFA（最终卡点，非代码 bug）**：手机点确认后 check 返回
   `error_code=2046 / account_flow=verify / verify_reason=ato`，
   "为保证账号安全，暂不支持此操作"——这是豆包的风控拦截，doubao2api
   原版遇 2046 也只 `continue`，状态永远停在 `scanned`、CLI 无限转圈。
   **修复**：`_poll_qr_connect` 识别 2046/verify/风控文案 → 设 ERROR +
   明确 error；CLI 的 `failed` 分支显示
   "登录失败: 豆包风控拦截：请在手机完成身份验证，或换网络/稍后重试
   (error_code=2046)"。mock 端到端验证通过（CLI 不再转圈，明确报错）。

注：doubao2api 的 Python 修复在外部目录，不属于本仓 git；本仓同步了
switch-protocol 的 ttwid 修复 + CLI 委托实现 + 文档。
