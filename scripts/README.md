# 打包脚本（跨平台适配 Batch 6）

图标资产（`assets/`，源由 `scripts/gen-icon.py` 生成，全手绘矢量路径、三平台渲染一致）：

- `nextnote.svg` 矢量源 → `nextnote.png`（512 预览）+ `icons/hicolor/{16,22,24,32,48,64,128,256}x…/nextnote.png`
- `nextnote.ico`（Windows 六档多分辨率）+ `nextnote.desktop`（Linux 入口与 MIME 关联）

对应 [docs/项目计划书.md](../docs/项目计划书.md) M3（打包与分发）。全部脚本从仓库根目录运行，产物在 `target/` 下。

| 平台 | 命令 | 依赖 | 产物 |
|---|---|---|---|
| Linux deb | `./scripts/package-deb.sh` | cargo-deb（自动安装） | `target/debian/*.deb` |
| Linux rpm | `./scripts/package-rpm.sh` | rpm-build | `target/rpm/RPMS/<arch>/*.rpm` |
| Linux AppImage | `./scripts/package-appimage.sh` | curl（自动下载 appimagetool） | `target/nextnote-*-x86_64.AppImage` |
| Linux Flatpak | 见 [flatpak/](flatpak/)（manifest 内含完整构建步骤） | flatpak-builder | flatpak 本地安装 |
| macOS | `./scripts/package-macos.sh` | Xcode CLT；双架构需两个 rust target | `target/NextNote.app` |
| Windows | `pwsh ./scripts/package-windows.ps1` | 无 | `target/nextnote-*-windows-x64.zip`（便携） |

## 尚未启用（待决策项，见 docs/项目计划书.md M3）

- **签名**：macOS 公证（Apple Developer $99/年）与 Windows 代码签名（SmartScreen）未配置；
  `package-macos.sh` 预留 `CODESIGN_ID` 环境变量入口。
- **Windows 安装器**：当前为便携 zip；MSI（cargo-wix）/ winget manifest 待签名决策后补。
- **真实安装冒烟**：方案 Batch 6 验收 gate 要求三渠道真实安装各一次——需在对应平台环境执行（产物链路已就绪）。
- **Flathub 提交**：manifest 已就绪（`flatpak/`），提交流程需 metainfo（appstream）与截图补齐后评估。

## CI

- `.github/workflows/ci.yml`：三平台测试矩阵（Linux 另跑 fmt/clippy）+ xvfb 真实窗口自测 + bench。
- `.github/workflows/release.yml`：推送 `v*` tag 触发，verify 门禁（tag ↔ 版本号一致、版本一致性、
  fmt、clippy、测试）全绿后三平台并行打包，再由 `publish` job 汇总产物、生成 `SHA256SUMS-*`
  与发布说明并创建 GitHub Release。支持 `workflow_dispatch` 手动预演（只构建、不发布）。
