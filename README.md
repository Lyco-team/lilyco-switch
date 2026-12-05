# lilyco-switch

统一多 AI 工具账号入口：终端二维码登录 + 账号切换（Rust，按 lyco_dev 规范）。

覆盖 **WorkBuddy / Trae / Qoder / 豆包 / 千问 / Kimi / ZCode** 共 7 个工具，
三条登录通道（API-state / PKCE 设备流 / CDP 网页扫码）均已真机验证。
详见 [docs/architecture.md](docs/architecture.md)。

## 安装

```bash
cargo install lilyco-switch                        # 从 crates.io 源码安装
cargo binstall lilyco-switch                       # 预编译二进制（推荐，需 Release 资产）
cargo binstall --manifest-path crates/switch-cli/Cargo.toml lilyco-switch  # 本地 manifest
```

crates.io 已发布 4 个 crate：`lilyco-switch`（CLI）、`switch-protocol`、`switch-qrterm`、`switch-core`，均 v0.1.0 / MIT OR Apache-2.0。
发布时注意：workspace 内 crate 的 path 依赖必须同时声明 `version = "0.1.0"`，
且 `cargo publish` 需 `--registry crates-io` 绕过本机 mirror 替换。

发布流程：仓库 `Lyco-team/lilyco-switch`，push `v*` tag 触发
`.github/workflows/release.yml`，构建 6 target 并上传 `lilyco-switch-{target}.tgz`
到 GitHub Release；binstall 按 `{ repo }/releases/download/v{ version }/{ name }-{ target }.tgz` 下载。

## 快速开始

```bash
cargo test --workspace
cargo run -p lilyco-switch -- help
cargo run -p lilyco-switch -- list                      # 汇总所有工具账号
cargo run -p lilyco-switch -- workbuddy cn              # CN 版终端 QR
cargo run -p lilyco-switch -- qoder global              # Qoder 国际版 PKCE 终端 QR
cargo run -p lilyco-switch -- doubao work --fresh       # CDP 登录豆包第二账号
cargo run -p lilyco-switch -- doubao-client work         # 豆包客户端 QR 登录（passport API）
cargo run -p lilyco-switch -- models                     # 列所有工具模型
cargo run -p lilyco-switch -- gateway start              # 启动豆包多模型网关（OpenAI 兼容）
```

## 通道说明

- **WorkBuddy / Qoder**：`qrcode` crate 编码授权 URL + 纯 ASCII `██`/空格终端输出，
  SSH/无桌面可扫（已用 zbarimg 反扫验证 URL 完全一致）。
- **豆包 / 千问 / Kimi / ZCode**：委托本机 `lwebai`（lilyco-webai，CDP 驱动网页扫码，cookie 0600 落盘），
  第二参数是账号名，后续 flag 透传 lwebai。
- **豆包客户端**（`doubao-client`）：抖音 passport QR 登录（非网页 CDP），cookie 0600 落盘；
  配合 `gateway` 子命令启动 doubao2api 多模型网关（BuddySwitch external-gateway 模式），
  支持豆包/DeepSeek/Kimi/GLM 等模型，OpenAI 兼容 `/v1/*`。
- **Trae**：需本机 Trae 客户端 icube 设备私钥，给出明确前置错误提示（不静默失败）。

## 独立标准 API 聚合网关

新增 [gateway/](gateway/README.md) 子工作区：标准 OpenAI API、明确的免费模型白名单、故障转移、模型与账户冷却。与原扫码登录及豆包网关命令独立，不修改现有发布流程。
