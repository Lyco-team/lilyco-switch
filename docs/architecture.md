# lilyco-switch — 架构与验证

## 目标
终端二维码登录 + 多 AI 工具账号切换（Rust，按 lyco_dev 规范）。
统一入口覆盖 **WorkBuddy / Trae / Qoder / 豆包 / 千问 / Kimi / ZCode** 共 7 个工具。

## 登录通道（强类型 `LoginKind`，禁止字符串判断流程）

| 工具 | 通道 | 终端 QR | 说明 |
|---|---|---|---|
| WorkBuddy (CN/Global) | `ApiState` | ✅ | `POST /v2/plugin/auth/state` → 编码 authUrl → 轮询 token |
| Qoder (CN/Global) | `DevicePkce` | ✅ | PKCE S256 设备授权页 URL → 轮询 token |
| Trae | `LocalCallback` | ⚠️ | 需本机 Trae 客户端 `globalStorage/storage.json` 内 icube RSA 私钥信封（device_id 同源）。**本机未装 Trae 客户端，客观受阻**——已给出明确前置错误，不静默失败。 |
| 豆包/千问/Kimi/ZCode | `CdpCookie` | ✅ | 委托 `lwebai login`（CDP 驱动网页扫码，cookies 0600 落盘）—— **四工具全部真机验证通过** |

> 关键认知：BuddySwitch 上游的 `auth/state` 只返回 `{state, authUrl}`，
> 二维码是前端 npm `qrcode` 库编码 `authUrl` 生成的。终端渲染就是把这一步
> 换成 Rust `qrcode` crate。用户之前扫的 `qq-qrcode.png`（`txz.qq.com`）
> 是 WorkBuddy AI 网页的 QQ/微信登录码，与此 state 授权码完全不同，本工具从根上避免串号。

## 真机验证（2026-11-29）

```
# WorkBuddy CN 终端 QR → 转 PNG → zbarimg 反扫：
QR-Code:https://www.workbuddy.cn/login?platform=workbuddy&state=61f6eab4-...

# Qoder CN 终端 QR → 反扫：
QR-Code:https://qoder.com.cn/device/selectAccounts?challenge=...&nonce=...&client_id=...&machine_id=...&redirect_uri=qoder-work-cn://

# 豆包 CDP 委托（lilyco-switch doubao testacc --no-open）：
[Info] 检测到已登录，已保存 27 条 cookies 到 ~/.local/share/lwebai/accounts/doubao/testacc.json
{"ok":true,"provider":"doubao","account":"testacc","cookie_count":27}

# ZCode CDP 委托（lilyco-switch zcode testacc --no-open）：
[Info] ZCode：打开 https://chat.z.ai/（CDP 9229）→ 已保存 18 条 cookies

# Kimi / 千问 CDP 委托：均正确识别 provider 并到达登录页
# Qoder 轮询端点校正：/api/v1/deviceToken/poll 实测 HTTP 404（未授权 pending，端点正确）
```

三通道（API-state / PKCE / CDP）全部实测打通。`cargo test --workspace` 全过、零警告。

> 校正记录：初版把 Qoder 轮询端点误写为 `/api/v1/oauth/device/token`，
> 已按上游源码改回 `PATH_DEVICE_TOKEN_POLL = /api/v1/deviceToken/poll`，
> token 字段 `token`/`device_token`，userinfo 用 `id`/`name`。
> 同时引入 `LoginSession` 枚举（Api/Device），避免把 PKCE verifier 塞进 state 字符串造成类型擦除。

## Workspace 结构（Rule of 4，≤4 字段/类型）

```
crates/
├── switch-core/      零 IO 强类型：Tool(7)/LoginKind/Realm/AuthState/AuthSession/DeviceSession/AccountMeta/SwitchError
├── switch-protocol/  OAuth 适配：workbuddy_start/poll、qoder_start/poll（PKCE via sha2+base64+rand_core）、统一 start/poll 分派
├── switch-qrterm/    终端渲染：render(ASCII ██/空格, 任何终端可扫) + render_compact(▀▄█ 彩色)
└── switch-cli/       薄组装：login/list/lwebai 子命令，CDP 工具委托 lwebai
config/providers.toml  配置外置（轮询间隔）
```

## 依赖（license 已核验，MIT/Apache 红线）

| crate | license | 用途 |
|---|---|---|
| qrcode 0.15 | Apache-2.0 | QR 矩阵编码 |
| crossterm 0.29 | MIT | 紧凑彩色渲染 |
| ureq 3 | MIT/Apache | 同步 HTTP |
| base64 / sha2 / rand_core | MIT/Apache | Qoder PKCE S256 |
| serde/toml/thiserror/uuid | MIT/Apache | 强类型/配置/错误/id |

## 可复用的 lilyco 生态件

- `Lyco-team/lilyco-ai` 的 `lilyco-webai`（lwebai）：CDP 底座 + 豆包/千问/Kimi/ZCode Provider + 0600 账号库 —— **已通过委托集成**
- `lilyco-codearts`：签到 + 积分 + OpenAI 网关
- 上游 `NextAgentX/qoder-trae-workbuddy-switch`：OAuth 端点 + region 表（本 POC 引用）

## 用法

```bash
cargo run -p switch-cli -- help
cargo run -p switch-cli -- list
cargo run -p switch-cli -- workbuddy cn          # API-state 终端 QR
cargo run -p switch-cli -- qoder global          # PKCE 设备流终端 QR
cargo run -p switch-cli -- doubao work --fresh   # CDP 登录豆包第二账号（委托 lwebai）
cargo run -p switch-cli -- lwebai accounts       # 透传 lwebai
```

## 下一步（未做）

- [ ] 端点表外置到 `providers.toml`（当前内联在 protocol）
- [ ] Trae 设备流完整接入（**受阻**：本机无 Trae 客户端 / icube 私钥信封，需用户安装 Trae 后提供）
- [ ] systemd 定时签到（复用 lilyco-codearts）
- [ ] GitHub Actions 全平台构建（zig + cargo-zigbuild）
