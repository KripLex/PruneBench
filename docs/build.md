# 编译与测试

[返回首页](../README.md) · [使用指南](guide.md)

源码面向 Windows x64，需 Rust MSVC 工具链、Visual Studio C++ 构建工具和 Windows SDK。项目通过 rust-toolchain.toml 固定 Rust 1.100.1。首次构建需要下载 Cargo.lock 中的依赖。编译和默认测试无需连接设备。

```powershell
cargo build --locked
cargo fmt --check
cargo test --locked
cargo clippy --locked --all-targets --no-deps -- -D warnings
pwsh -NoProfile -File ./scripts/build-release.ps1
```

开发构建生成 `target/debug/PruneBench.exe`。制作 Windows x64 发行包请使用 PowerShell 7.3 或更新版本运行上面的脚本，已缓存依赖时可追加 `-Offline`。普通 Cargo 构建仅供本地开发，可能包含本机编译路径。

脚本锁定依赖版本，在 `target/portable` 中构建，重映射工程、用户目录、Cargo 与 Rust 工具链路径，关闭最终链接的调试信息。打包只包含程序、文档和指定图片。脚本重新打开 ZIP，逐项检查本机路径、PDB 引用和程序校验值。校验通过后将 EXE、ZIP 和 SHA-256 校验文件写入 `dist/hardened`。这些文件未进行代码签名。脚本不会发布到 GitHub。

## 源码导览

- assets/ 包含「分枝」图标的标准与小尺寸 SVG、内嵌 PNG 和多尺寸 ICO。build.rs 在 Windows 构建时嵌入图标和版本信息。
- src/app_paths.rs 统一处理新旧数据目录和环境变量。
- src/list_ui.rs 提供两端共用的设备信息、列表密度、排序、场景和建议筛选。
- src/main.rs 负责窗口、筛选、确认对话框、异步调度和会话记录。
- src/tool.rs 统一检查 ADB 和 HDC 来源、路径、程序及配套库指纹，管理本机确认记录。
- src/command.rs 负责调试工具的进程、输出和超时。src/adb.rs 负责 Android 设备发现、操作保护和结果复核。
- src/hdc.rs 负责鸿蒙设备、应用清单、HAP 解析和操作复核。src/hdc/recovery.rs 负责手机设置导航、恢复按钮定位和恢复结果核验。src/harmony_ui.rs 管理鸿蒙页面、分批扫描和确认流程。src/harmony_ui/multi.rs 负责多选、批量执行与结果明细。
- src/hdc/catalog.rs 收录鸿蒙包名、用途、风险和场景规则，src/hdc/smart.rs 负责采样与评估，src/harmony_ui/smart.rs 负责智能精简列表和详情。
- src/package_manifest.rs 统一检查 APK 和 HAP 的 ZIP 清单条目、文件头和大小。src/apk.rs 解析 Android 二进制清单，不执行 APK 代码，不做签名可信度判断。
- src/analysis.rs 和 src/smart_ui.rs 负责品牌规则、实时采样、风险解释、快照与还原预览。
- src/catalog.rs 保存本机应用名称对照和四批清单。
- src/batch.rs 管理本地目标状态、差异比对及单步执行，src/batch_ui.rs 负责多选和批量操作流程。
- src/flow_test.rs 及 tests/support 中的 ADB 和 HDC 模拟程序使用临时目录做端到端命令测试，不访问真实设备。
