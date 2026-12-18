# Kiri Slint · macOS 界面核对

窗口名称取自 `tests/baseline.tsv`。原版入口在 `src/main.tsx`，对照组件在 `src/windows`。原版前端通过 `docs/demos/full-flow` 的模拟 IPC 加载测试图片。Slint 预览使用同一张测试图片。两种渲染器的字体、窗口装饰、光标及数据状态有差异。下面记录已接入的路径和验收范围。

| 原版窗口 | 当前实现 | 已核对内容及限制 |
|---|---|---|
| OverlayWindow | ui/overlay.slint · Overlay | 模式选择、拖动、工具切换、标注、选区尺寸、取色、完成。对照模式条，另测 Metal 提交。快捷键角标与工具属性栏仍有差异。 |
| LibraryWindow | ui/library.slint · Library | 对照 1100 × 760 素材库，复查 940 × 640。按日期、列数排卡片，支持搜索、选择和拖框。设置按原版通用、快捷键、文字识别、关于分组。两种宽度均检查四个标签，未验证全部语言及菜单。 |
| CountdownWindow | ui/chrome.slint · Countdown | 112 × 112 预览。复用录制面板，支持取消。 |
| ControlPanelWindow | ui/library.slint · SessionPanel | 录制选项、拖动、暂停、继续和停止。控制条高度 44 px，未做多屏实录对比。 |
| ScrollCaptureWindow | SessionPanel · scrolling | 深色面板、预览、暂停、取消、贴图、完成。长图预览和极窄区域仍需实机验证。 |
| ScrollCaptureRegionWindow | platform/macos/capture.m | 非激活面板与镂空遮罩。未对比原版选区边缘像素。 |
| RippleWindow | platform/macos/capture.m | 本地点击动画，录制输出仍由 ScreenCaptureKit 处理。未验证录制文件中每帧效果。 |
| RecordingRegionWindow | platform/macos/capture.m | 录制区域边框和控件定位。未验证跨空间与跨屏全组合。 |
| EditorWindow | ui/library.slint · Photo | 对照初始状态，实际执行裁剪保存。支持图层、文本、OCR、二维码和复制。选择工具支持新增及重开标注的命中、移动、删除、撤销与重做。属性编辑和变形手柄仍有差异。 |
| ViewerWindow | Library · viewer | 独立窗口。对照图片黑底查看器，额外操作在更多菜单。测试视频剪辑、图层、草稿和导出。时间轴上沿拖动预览并在松手时精准定位，下方拖动排序。视频布局仍有差异。 |
| PinWindow | ui/overlay.slint · Pin | 窗口移动、置顶、缩放预设、平移、透明度与取色。右下角等比调整尺寸，触控板手势未逐项验收。 |
| ToastWindow | ui/feedback.slint · ToastWindow | 对照截图完成态，接入复制、贴图和回收站。完成态停留 8 秒，移入回收站后可在 3 秒内撤销，悬停时暂停计时。录制进度和失败态未完全复刻。 |
| ConfirmWindow | ui/feedback.slint · ConfirmWindow | 回收站清空、永久删除和失效记录移除。保留原生敏感操作确认。 |

## 验证方法

在仓库根目录运行。临时素材库不读取用户数据。真实窗口测试使用可丢弃的视频样本。首帧和拖动测试需要具备屏幕录制权限的签名诊断包，不能用离屏截图代替。

```sh
cargo run --locked --release -p kiri-desktop --features probe --example gui_check -- target/gui-previews
cargo run --locked --release -p kiri-desktop --features probe --example library_check -- /path/to/fixture.mp4
cargo xtask test
./scripts/check.sh --quick ci
```

截图测试从内部触发开始计时，以带当前画面标记的 Metal drawable 的呈现时间为终点。未测物理键盘输入延迟。主进程初始化、冷截、热截和拖动是四项不同指标。正式应用不带测试入口。

## 设置页

原版前端演示环境缺少 Dock、登录启动和全局快捷键接口，显示的是读取失败状态。Slint 离屏示例使用合成的开关和按键值，实际应用读取本机设置。原版上游更新入口在独立版本中保留为查看版本，打开分支项目的发布页。通用下方的更多菜单保留本地素材库恢复、录制任务和自动保存选项。快捷键录入时 Esc 取消，Delete 清除，单键绑定需确认。远程识别沿用凭据存储和逐图授权。
