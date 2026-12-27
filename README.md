<p align="center">
  <img src="assets/prunebench.png" width="88" alt="剪枝台图标">
</p>

# 剪枝台 PruneBench

在 Windows 上管理 Android 和 HarmonyOS 应用。查看预装应用的用途、依赖和风险，再决定哪些要保留。支持批量操作、逐项核验、快照对比和重启后检查。

**[下载 Windows x64 版](https://github.com/KripLex/PruneBench/releases/latest/download/PruneBench-Windows-x64.zip)** · [发布说明与校验值](https://github.com/KripLex/PruneBench/releases/latest) · [使用指南](docs/guide.md) · [编译与测试](docs/build.md)

![剪枝台的 Android 智能精简页面，展示阅读场景下的应用用途、停用风险和建议](assets/prunebench-smart-debloat.png)

*图为 v0.3.0 的「智能精简」页面，使用演示数据。* [查看原图（1920 × 1245）](assets/prunebench-smart-debloat.png?raw=true)

## 快速开始

1. 解压下载的 ZIP，并按设备类型准备调试工具。发行包不含 ADB 或 HDC。
2. 在设备上开启 USB 调试，用数据线连接电脑，解锁并确认授权。
3. 运行 `PruneBench.exe`，在左上角选择系统，核对设备和用户。首次完整扫描会在本机保存快照。
4. 打开「智能精简」，点「详情」查看影响。勾选后先核对清单，确认后才执行。

| 设备 | 需要的工具 | 支持的操作 |
| --- | --- | --- |
| Android | [Android SDK Platform-Tools](https://developer.android.com/tools/releases/platform-tools?hl=zh-cn) 中的 ADB | 安装 APK、卸载第三方应用、批量停用和重新启用 |
| HarmonyOS | [DevEco Studio 工具链中的 HDC](https://developer.huawei.com/consumer/cn/doc/HarmonyOS-Guides/hdc/) | 安装 HAP、批量卸载允许移除的预装应用、按系统清单恢复 |

> **先备份重要数据。** 快照只记录应用清单和属性。Android 可还原符合条件的应用启停状态，鸿蒙只能恢复系统仍提供恢复入口的应用。两者都无法找回已删除的应用数据或回退版本。
