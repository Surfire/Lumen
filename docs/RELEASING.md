# 发布与分发指南（Releasing Lumen）

Lumen 支持 **macOS（Path B 社区签名 / Path A Developer ID 公证）** 与 **Windows（免 UAC 8 语安装版 + 零残留便携版）** 双平台统一发布，共用 [`.github/workflows/release.yml`](../.github/workflows/release.yml)、[`scripts/package-release.sh`](../scripts/package-release.sh) 与 [`scripts/build-win-installer.ps1`](../scripts/build-win-installer.ps1)。

> **强制铁律**：任何 **RC / GA 正式发布**在打 tag 推送前，必须先跑通自动化门禁 [`scripts/check-release-readiness.py`](../scripts/check-release-readiness.py)，并将完整发布包清单呈交项目维护者明确确认后方可放行，**禁止未经确认自动打标发布**。

---

## 一、双端发版强门禁 Checklist（每次发版逐项打钩）

### 阶段 1：代码与版本号对齐（RC & GA 必做）
- [ ] **8 处版本与构建号同步一致**：
  - `Cargo.toml`、`Cargo.lock`（`lumen`）
  - `windows/Cargo.toml`、`windows/Cargo.lock`（`lumen`、`lumen-win`）
  - `scripts/build-app.sh`（`CFBundleShortVersionString` 与 `CFBundleVersion`）
  - `scripts/build-win-installer.ps1`（`$Version`）
  - `windows/installer/lumen.iss`（`MyAppVersion`）
  - `windows/src/shell.rs`（`LUMEN_BUILD_NUMBER` 默认回退值与 `CFBundleVersion` 一致）
- [ ] **macOS 验证门禁全绿**：
  - `cargo fmt --check && cargo clippy --locked --all-targets -- -D warnings && cargo test --locked`
  - `LUMEN_SMOKE=1 scripts/build-app.sh` + `smoke-app.py` / `smoke-launcher.py` / `smoke-relaunch.py` / `smoke-translation.py`
  - 纯正式构建 `scripts/build-app.sh`（确认 `Info.plist` 版本与 build 号正确）
- [ ] **Windows 验证门禁 + 实机交互验签**：
  - `cargo fmt --manifest-path windows/Cargo.toml --check`
  - `cargo clippy --manifest-path windows/Cargo.toml --locked --all-targets -- -D warnings`
  - `cargo test --manifest-path windows/Cargo.toml --locked`
  - 涉及 GUI 交互改动时，在真实 Windows 桌面 / 活动 RDP 会话完成实机验证（无残余控制台窗口、热键呼出、预览/Markdown 渲染、无新增 panic 日志）。

### 阶段 2：文档、官网、Wiki 与宣传素材同步（GA 正式版必做）
- [ ] **[`CHANGELOG.md`](../CHANGELOG.md)**：顶部补齐该版本完整中文更新记录（RC 与 GA 均须更新）。
- [ ] **[`README.md`](../README.md) & [`README.en.md`](../README.en.md)**：同步版本亮点、基准实测数据与指令速查表。
- [ ] **官网 [`site/index.html`](../site/index.html) & [`site/app.js`](../site/app.js)**：同步中英文版本文案、实测指标与 `site/assets/video/` 最新宣传片/封面，并清理不再引用的旧版视频文件。
- [ ] **双语 Wiki [`wiki/*.md`](../wiki/Home.md)**：同步更新 `Home.md`、`_Footer.md` 及对应中英使用指南（确保 CLI/设置路径全部与实测一致，不留旧版本号）。
- [ ] **（如制作新宣传片）**：完成创意审定 + 逐帧视觉质检（16:9 & 9:16 安全区、零裁切、零孤行、音画同步与 `-14 LUFS` 响度校验）。

### 阶段 3：发版前自动校验 + 人工确认放行（不可跳过）
- [ ] 运行发版前自动校验脚本，**0 报错**：
  ```sh
  python3 -B scripts/check-release-readiness.py --version <X.Y.Z>
  ```
- [ ] 汇总完整发布包（改动清单、验证结果、Release Notes 草稿、宣传片预览路径）交由维护者确认并获得明确 **「确认发布」** 授权。

### 阶段 4：合并、打标与监控自动化流水线
- [ ] 发起 PR 等待 `CI/verify`（macOS）与 `CI/verify-windows`（Windows）全绿后合并至 `main`。
- [ ] **避免 `macos-15` 槽位抢占（方案 A）**：合并发布 PR 后若需立即打标，先取消该合并提交在 `main` 上重复触发的 `CI` push run（同一棵代码树刚在 PR CI 全绿，且 `Release` 工作流紧接着会再执行完整构建与门禁校验），或等待其完成释放 `macos-15` 槽位后再推 Tag：
  ```sh
  gh run list --workflow=ci.yml --branch main --limit 3
  # 若合并提交的 main push CI 正在 queued/in_progress：
  gh run cancel <run_id>
  ```
- [ ] 在合并后的 `origin/main` 提交上打附注标签并推送，触发 `.github/workflows/release.yml` 与 `.github/workflows/pages.yml`：
  ```sh
  git tag -a v<X.Y.Z> <main_sha> -m "Lumen v<X.Y.Z> (build <N>)"
  git push origin v<X.Y.Z>
  ```
- [ ] 手动补发时，选择发布标签作为工作流运行来源。两端构建提交必须与工作流的 `GITHUB_SHA` 一致，才能生成对应的构建来源证明。无签名演练仍跳过发布和证明。
- [ ] 监控 `Release` 工作流直至 `build-macos`、`build-windows`、`publish` 与 `Surfire/homebrew-tap` 自动同步全部成功。

### 阶段 5：发版后收尾与线上全链路复核（GA 正式版必做）
- [ ] 按 [SECURITY.md](../SECURITY.md#verifying-release-provenance) 验证双端产物和 `SHA256SUMS.txt` 的来源证明，保留发布说明中的验证命令。
- [ ] 用完整双语 Release Notes 更新 GitHub Release 正文（确保附件文件名与实际一致）。
- [ ] **推送同步线上 GitHub Wiki**：
  ```sh
  sh scripts/sync-wiki.sh --push -m "docs(wiki): publish bilingual Lumen v<X.Y.Z> Wiki"
  ```
- [ ] **按真实 `SHA256SUMS.txt` 同步包管理器清单**：
  - 同步仓内模板 [`packaging/homebrew/Casks/lumen.rb`](../packaging/homebrew/Casks/lumen.rb) 的 `version` 与 `sha256`（与线上 `Surfire/homebrew-tap` 一致），提 PR 合并进 `main`；
  - **WinGet 暂缓**：`Lumen.Lumen` 已被 `microsoft/winget-pkgs` 其他应用占用，核实新唯一 `PackageIdentifier` 前勿提交 WinGet 清单或推荐 `winget install Lumen.Lumen`，Windows 端统一通过 GitHub Releases 安装包分发。
- [ ] 运行发版后全链路线上复核，确认 **Release 资产、Homebrew Tap、GitHub Pages 与线上 Wiki 全部绿灯**：
  ```sh
  python3 -B scripts/check-release-readiness.py --version <X.Y.Z> --post-release
  ```

---

## 二、macOS 签名与公证模式（Path B vs Path A）

### Path B：社区分发（无付费开发者账号，当前默认）
CI 在 `macos-15` Runner 上执行 Rust 测试、Universal（`arm64` + `x86_64`）纯 Release 构建、`smoke-app.py`，并调用 `LUMEN_ALLOW_UNSIGNED=1 scripts/package-release.sh` 产出并上传：
- `Lumen-macos-universal.dmg`（Apple Silicon + Intel 通用拖拽安装镜像）
- `Lumen-macos-universal.zip`（Homebrew Cask / CLI / 原位更新通用压缩包）
- `lumen-update.json`（版本元数据清单）
- `SHA256SUMS.txt`（全部 macOS + Windows 产物的 SHA-256 校验列表）

种子用户首次打开若遇 Gatekeeper 提示，可执行一次：
```sh
xattr -dr com.apple.quarantine /Applications/Lumen.app
```
或使用 `brew install --cask --no-quarantine surfire/tap/lumen` 跳过隔离属性。

### Path A：Apple Developer ID 签名 + 公证（零流程重写）
配置以下 GitHub Repository Secrets 后，`release.yml` 自动切换至 Path A 并额外生成 `lumen-update.json.cms`：

| Secret | 用途 |
| :--- | :--- |
| `APPLE_CERT_P12_BASE64` | Base64 编码的 Developer ID `.p12` 证书 |
| `APPLE_CERT_PASSWORD` | `.p12` 导入密码 |
| `LUMEN_SIGN_IDENTITY` | 签名身份名称（如 `Developer ID Application: ...`） |
| `LUMEN_MANIFEST_KEY_PEM` | 与该证书公钥配对的 PEM 私钥，用于生成 `lumen-update.json.cms` |
| `APPLE_NOTARY_KEY_ID` / `APPLE_NOTARY_ISSUER_ID` / `APPLE_NOTARY_KEY_P8` | （可选）App Store Connect API 密钥，启用 `xcrun notarytool` 自动公证与装订 |

---

## 三、本机干跑与 Homebrew Tap 自动同步

### 本地干跑校验 macOS 打包产出
```sh
printf 'Release notes preview\n' > /tmp/lumen-notes.txt
LUMEN_ALLOW_UNSIGNED=1 scripts/package-release.sh /tmp/lumen-dist /tmp/lumen-notes.txt
(cd /tmp/lumen-dist && shasum -a 256 -c SHA256SUMS.txt)
```

### Homebrew Tap 自动同步（`Surfire/homebrew-tap`）
在 GitHub Repository Secrets 配置 `HOMEBREW_TAP_TOKEN`（授予 `Surfire/homebrew-tap` `Contents: Read and write` 权限的 Fine-grained PAT）：
- **非预发布 GA 标签**：`Release` 工作流发布完成后自动从 `lumen-update.json` 与 `SHA256SUMS.txt` 读取 `version` 与 `Lumen-macos-universal.zip` SHA-256，更新 `Surfire/homebrew-tap/Casks/lumen.rb`，执行 `ruby -c` 校验并自动推送至 `main`。
- **预发布（`-rc.N` / `-beta.N`）或未配置 Token**：安全跳过同步，不影响主发版流水线。
