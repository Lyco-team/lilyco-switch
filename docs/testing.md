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

## 测试清单（19 个）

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
| switch-cli | `client_cookie_saved_with_0600` | cookie 落盘 0600 + 内容正确 |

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

机制：`DoubaoChatClient.chat_completion(text, need_deep_think)`，
`need_deep_think` 0=快速/1=思考/3=专家，走豆包客户端 API（非网页 CDP）。
4 个 conversation_id 全不同 → 证明每次切换真正发起独立请求，模型切换生效。

## 本次修复（测试驱动发现的真实 bug）

1. mock server 死锁（阻塞 `incoming()`）→ 改 nonblocking + poll。
2. mock HTTP `Content-Length` 因多余空行错位 → 显式拼头。
3. **生产 bug**：confirmed 的 redirect 可能是相对路径 → 生产代码拼接 base
   （`doubao_client_full_login_flow` 测出来的）。
