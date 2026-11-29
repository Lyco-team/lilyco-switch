# lilyco-switch

终端二维码登录 + 多 AI 工具账号切换（Rust，按 lyco_dev 规范）。

当前状态：**POC 已验证**——终端 ASCII 二维码可被 zbarimg 反扫还原为授权 URL。
详见 [docs/architecture.md](docs/architecture.md)。

## 快速验证

```bash
cargo test --workspace
cargo run -p switch-cli -- workbuddy cn     # CN 版
cargo run -p switch-cli -- workbuddy global # 国际版（WorkBuddy AI）
```

## 为什么是终端二维码

BuddySwitch 上游 `POST /v2/plugin/auth/state` 返回 `{state, authUrl}`，
前端用 npm `qrcode` 把 `authUrl` 编码成码。本工具把这一步搬到终端：
`qrcode` crate 出矩阵 + ASCII `██`/空格 渲染，SSH/无桌面可用，且不会把
QQ/微信网页登录码与 state 授权码搞混。
