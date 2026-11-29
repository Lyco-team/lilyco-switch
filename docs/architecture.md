# lilyco-switch — 可行性 POC 与架构

## 一句话目标

把 BuddySwitch 的「API 拿授权 state → 二维码编码 → 轮询 token」链路搬到**纯 Rust 终端**，
按 `lyco_dev` 规范模块化，支持 WorkBuddy / Trae / Qoder 多工具多账号切换。

## 关键发现（为什么可行）

1. **BuddySwitch 自己不生成登录二维码**。`POST /v2/plugin/auth/state` 只返回
   `{ state, authUrl }`。前端 `auth-link-panel.tsx` 用 npm `qrcode` 把 `authUrl`
   编码成二维码。→ 终端渲染就是把这一步换成 Rust `qrcode` crate。

2. **你扫错的码是另一种东西**。`qq-qrcode.png`（`txz.qq.com`）是 WorkBuddy AI
   网页登录页里 QQ/微信登录的码，和 state 授权码（`www.workbuddy.cn/login?state=...`）
   完全不同。本 POC 渲染的是后者，从根上避免串号。

3. **CDP 路线不适用**。`lilyco-webai` 是截图网页二维码（PNG），拿不到 URL 字符串；
   本 POC 走 API + 重新编码，才能纯终端渲染。

## 真机验证（2026-11-29）

```
cargo run -p switch-cli -- workbuddy cn
# 终端输出 ASCII 二维码 → 转 PNG → zbarimg 反扫：
QR-Code:https://www.workbuddy.cn/login?platform=workbuddy&state=a1feef06-...
```

与后端返回的 `verificationUri` **逐字一致**，证明链路成立。

## Workspace 结构（Rule of 4）

```
crates/
├── switch-core/      零 IO 强类型：Tool/Realm/AuthState/AuthSession/AccountMeta/SwitchError
├── switch-protocol/  OAuth 适配：start(state) + poll_once(token)，端点差异查表
├── switch-qrterm/    终端渲染：render(ASCII ██/空格) + render_compact(▀▄█ 彩色)
└── switch-cli/       薄组装层：start → 渲染 → 轮询
config/providers.toml 配置外置（轮询间隔 / 超时）
```

## 依赖（license 已核验，符合 MIT/Apache 红线）

| crate | 版本 | License | 用途 |
|---|---|---|---|
| qrcode | 0.15 | Apache-2.0 | QR 矩阵编码 |
| crossterm | 0.29 | MIT | 紧凑彩色渲染 |
| ureq | 3 | MIT/Apache | 同步 HTTP |
| serde/toml/thiserror/uuid | — | MIT/Apache | 强类型/配置/错误/id |

## 可复用的 lilyco 生态件

- `Lyco-team/lilyco-ai` 的 `lilyco-webchat-core`：CDP 底座、Bearer 鉴权、限流
- `lilyco-webai`：Provider enum + 多账号池（0600 账号文件）
- `lilyco-codearts`：签到 + 积分 + OpenAI 网关
- 上游 `NextAgentX/qoder-trae-workbuddy-switch`：OAuth 端点与 region 表（本 POC 已引用）

## 下一步（未做）

- [ ] 把端点表外置到 `providers.toml`（当前内联在 protocol）
- [ ] 账号库落盘（0600 + WAL），复用 lilyco-webai 的 accounts 模式
- [ ] 把 Trae / Qoder 的 OAuth 流程接入 protocol
- [ ] systemd 定时签到（复用 lilyco-codearts）
- [ ] GitHub Actions 全平台构建（zig + cargo-zigbuild）
