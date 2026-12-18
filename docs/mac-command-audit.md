# macOS 原生命令核对表

逐行对照 [e1157c0 基线](../tests/baseline.tsv)，保留条件编译产生的两个 start_capture。135 条声明，134 个名称。仅统计命令入口，架构替代表示交互或状态模型已改变。代码映射不代表逐项实机验收通过。

Mac 保留 129 条命令的用途，118 条有原生实现，11 条由原生交互替代。第 40、110–112 条仅用于 Linux。第 129、130 条按独立分支的分发要求禁用。

### 验证范围

- 运行 `cargo xtask test` 会检查每行的原名、顺序、原路径和原行号，以及目标源码文件和检索词。这个检查只能发现清单漂移。
- `library_check` 在临时库中调用 Slint 窗口，覆盖剪辑、拖动排序、撤销、图层、工程保存、导出排队与取消、图片裁剪。导出任务保留提交时的工程快照，同时编码一项，最多等待八项。
- `roundtrip` 验证 Metal 底图、框选、连续绘制、取消、迟到帧和旧标注清理。签名的 `real_capture` 使用进程内触发和模拟移动，并按实际呈现的不同帧计数。初始化计时不含系统进程启动和快捷键注册。
- OCR 远程请求必须逐张确认。测试只使用本地样例。麦克风实录、真实远程服务、登录启动和用户素材库迁移不在自动化实机验证范围内。

### 对照清单

|序号|原命令|原文件及行号|处理|入口或检索词|可观察行为|
|---:|---|---|---|---|---|
|1|`export_selected_assets`|`src-tauri/src/batch_export.rs:54`|原生实现|[app/src/library/rows.rs](../app/src/library/rows.rs) `export`|批量导出并跳过已有文件|
|2|`get_gif_conversion_states`|`src-tauri/src/commands.rs:72`|架构替代|[app/src/movie/native.rs](../app/src/movie/native.rs) `show_jobs`|按素材查询 GIF 进度、排队和取消|
|3|`list_assets`|`src-tauri/src/commands.rs:202`|原生实现|[app/src/library.rs](../app/src/library.rs) `filtered`|分区列表及搜索|
|4|`set_favorite`|`src-tauri/src/commands.rs:243`|原生实现|[app/src/library.rs](../app/src/library.rs) `set_favorite`|切换收藏|
|5|`move_to_trash`|`src-tauri/src/commands.rs:252`|原生实现|[app/src/library.rs](../app/src/library.rs) `move_to_trash`|移入回收站|
|6|`restore_asset`|`src-tauri/src/commands.rs:263`|原生实现|[app/src/library.rs](../app/src/library.rs) `lib.restore`|恢复回收站素材|
|7|`permanently_delete`|`src-tauri/src/commands.rs:297`|原生实现|[app/src/library/mac.rs](../app/src/library/mac.rs) `purge`|确认后永久删除所选项|
|8|`empty_trash`|`src-tauri/src/commands.rs:319`|原生实现|[app/src/library/mac.rs](../app/src/library/mac.rs) `empty`|清空回收站并复核快照|
|9|`batch_move_to_trash`|`src-tauri/src/commands.rs:359`|原生实现|[app/src/library/rows.rs](../app/src/library/rows.rs) `batch_move_to_trash`|批量回收|
|10|`batch_restore`|`src-tauri/src/commands.rs:375`|原生实现|[app/src/library/rows.rs](../app/src/library/rows.rs) `batch_restore`|批量恢复|
|11|`batch_permanently_delete`|`src-tauri/src/commands.rs:391`|原生实现|[app/src/library/mac.rs](../app/src/library/mac.rs) `batch_permanently_delete`|批量永久删除|
|12|`batch_set_favorite`|`src-tauri/src/commands.rs:411`|原生实现|[app/src/library/rows.rs](../app/src/library/rows.rs) `batch_set_favorite`|批量加星或取消|
|13|`copy_asset`|`src-tauri/src/commands.rs:427`|原生实现|[app/src/library.rs](../app/src/library.rs) `"copy"`|复制图像|
|14|`copy_asset_file`|`src-tauri/src/commands.rs:464`|原生实现|[app/src/library/mac.rs](../app/src/library/mac.rs) `kiri_copy_file`|写入文件剪贴板|
|15|`open_asset`|`src-tauri/src/commands.rs:481`|原生实现|[app/src/library/mac.rs](../app/src/library/mac.rs) `"open"`|系统默认应用打开|
|16|`pin_asset`|`src-tauri/src/commands.rs:563`|原生实现|[app/src/library.rs](../app/src/library.rs) `"pin"`|贴图|
|17|`open_editor`|`src-tauri/src/commands.rs:671`|原生实现|[app/src/library.rs](../app/src/library.rs) `"photo"`|打开编辑器|
|18|`take_editor_qr_request`|`src-tauri/src/commands.rs:761`|架构替代|[app/src/photo.rs](../app/src/photo.rs) `editor-qr`|直接传递编辑快照|
|19|`get_asset`|`src-tauri/src/commands.rs:769`|原生实现|[app/src/library.rs](../app/src/library.rs) `asset_by_id`|按 ID 获取素材|
|20|`reveal_asset`|`src-tauri/src/commands.rs:782`|原生实现|[app/src/library/mac.rs](../app/src/library/mac.rs) `"reveal"`|Finder 定位|
|21|`get_library_status`|`src-tauri/src/commands.rs:808`|原生实现|[app/src/library.rs](../app/src/library.rs) `set_location`|显示路径及打开错误|
|22|`get_asset_availability`|`src-tauri/src/commands.rs:815`|原生实现|[app/src/library.rs](../app/src/library.rs) `asset_availability`|检查缺失|
|23|`reveal_library`|`src-tauri/src/commands.rs:837`|原生实现|[app/src/library/mac.rs](../app/src/library/mac.rs) `"folder"`|打开素材库目录|
|24|`retry_library`|`src-tauri/src/commands.rs:848`|原生实现|[app/src/library/mac.rs](../app/src/library/mac.rs) `ctx.retry`|重试连接|
|25|`choose_library_location`|`src-tauri/src/commands.rs:947`|原生实现|[app/src/library.rs](../app/src/library.rs) `migrate_library`|迁移到新位置|
|26|`restore_default_library`|`src-tauri/src/commands.rs:970`|原生实现|[app/src/library/mac.rs](../app/src/library/mac.rs) `"default"`|回到默认目录|
|27|`locate_library`|`src-tauri/src/commands.rs:993`|原生实现|[app/src/library/mac.rs](../app/src/library/mac.rs) `prepare_existing_location`|验证并定位已有库|
|28|`restore_missing_asset`|`src-tauri/src/commands.rs:1069`|原生实现|[app/src/library/mac.rs](../app/src/library/mac.rs) `restore_missing_asset`|验证替代文件并恢复|
|29|`remove_missing_asset`|`src-tauri/src/commands.rs:1195`|原生实现|[app/src/library/mac.rs](../app/src/library/mac.rs) `remove_missing_asset`|仅删除缺失记录|
|30|`list_pending_recordings`|`src-tauri/src/commands.rs:1208`|原生实现|[app/src/session.rs](../app/src/session.rs) `RecordingRecoveryStore`|列出待恢复录制|
|31|`get_recording_save_jobs`|`src-tauri/src/commands.rs:1228`|原生实现|[app/src/session.rs](../app/src/session.rs) `SAVE_DETAILS`|保存任务明细及待恢复信息|
|32|`retry_pending_recordings`|`src-tauri/src/commands.rs:1233`|原生实现|[app/src/session.rs](../app/src/session.rs) `recover`|重试恢复|
|33|`cancel_video_export`|`src-tauri/src/commands.rs:1421`|原生实现|[app/src/movie/native.rs](../app/src/movie/native.rs) `request_cancel`|取消视频导出|
|34|`import_media`|`src-tauri/src/commands.rs:1440`|原生实现|[app/src/library.rs](../app/src/library.rs) `import_one`|文件选择和拖入|
|35|`paste_clipboard_image`|`src-tauri/src/commands.rs:1525`|原生实现|[app/src/library/mac.rs](../app/src/library/mac.rs) `"paste"`|从剪贴板导入|
|36|`export_video_copy`|`src-tauri/src/commands.rs:1550`|原生实现|[app/src/movie/native.rs](../app/src/movie/native.rs) `export_video_with_annotations_controlled`|输出视频副本|
|37|`cancel_gif_conversion`|`src-tauri/src/commands.rs:1683`|原生实现|[app/src/movie/native.rs](../app/src/movie/native.rs) `gif.request_cancel`|取消 GIF|
|38|`convert_to_gif`|`src-tauri/src/commands.rs:1703`|原生实现|[app/src/movie/native.rs](../app/src/movie/native.rs) `export_gif_controlled`|编码 GIF|
|39|`start_capture`|`src-tauri/src/commands.rs:2060`|原生实现|[app/src/main.rs](../app/src/main.rs) `Job::Grab`|原生冻结|
|40|`start_capture`|`src-tauri/src/commands.rs:2183`|仅 Linux|—|Linux 条件分支|
|41|`capture_editor_painted`|`src-tauri/src/commands.rs:2597`|架构替代|[app/src/main.rs](../app/src/main.rs) `macos::stage`|同窗首帧回调后显示|
|42|`cancel_capture`|`src-tauri/src/commands.rs:2603`|原生实现|[app/src/main.rs](../app/src/main.rs) `sessions.cancel`|关闭并取消会话|
|43|`prepare_capture_annotation`|`src-tauri/src/commands.rs:2811`|架构替代|[app/src/main.rs](../app/src/main.rs) `refresh_marks`|同一画布进入标注|
|44|`confirm_capture`|`src-tauri/src/commands.rs:2853`|原生实现|[app/src/main.rs](../app/src/main.rs) `"done"`|完成截图|
|45|`save_file_dialog`|`src-tauri/src/commands.rs:3398`|原生实现|[app/src/photo.rs](../app/src/photo.rs) `"save-as"`|选择另存路径|
|46|`get_asset_annotation_project`|`src-tauri/src/commands.rs:3604`|原生实现|[app/src/photo.rs](../app/src/photo.rs) `AnnotationDocument`|载入标注工程|
|47|`prepare_asset_annotation`|`src-tauri/src/commands.rs:3649`|原生实现|[app/src/photo.rs](../app/src/photo.rs) `open`|打开原图和图层|
|48|`update_asset`|`src-tauri/src/commands.rs:3711`|原生实现|[app/src/photo.rs](../app/src/photo.rs) `save`|更新素材及工程|
|49|`rename_asset`|`src-tauri/src/commands.rs:3869`|原生实现|[app/src/library.rs](../app/src/library.rs) `rename_file`|重命名|
|50|`edit_asset_tag`|`src-tauri/src/commands.rs:3905`|原生实现|[app/src/library.rs](../app/src/library.rs) `edit_asset_tag`|修改标签|
|51|`edit_asset_tags`|`src-tauri/src/commands.rs:3936`|原生实现|[app/src/library/rows.rs](../app/src/library/rows.rs) `batch-add`|批量添加和删除标签|
|52|`copy_capture_color`|`src-tauri/src/commands.rs:3972`|原生实现|[app/src/main.rs](../app/src/main.rs) `"color"`|复制像素颜色|
|53|`open_library`|`src-tauri/src/commands.rs:3991`|原生实现|[app/src/library.rs](../app/src/library.rs) `fn open`|显示素材库|
|54|`copy_support_info`|`src-tauri/src/commands.rs:3999`|原生实现|[app/src/library/mac.rs](../app/src/library/mac.rs) `"support"`|复制诊断报告|
|55|`open_support_folder`|`src-tauri/src/commands.rs:4020`|原生实现|[app/src/library/mac.rs](../app/src/library/mac.rs) `"logs"`|打开日志及配置目录|
|56|`copy_text`|`src-tauri/src/commands.rs:4057`|原生实现|[app/src/recognition.rs](../app/src/recognition.rs) `"copy"`|复制文本|
|57|`start_recording_flow`|`src-tauri/src/commands.rs:4079`|原生实现|[app/src/commands.rs](../app/src/commands.rs) `"--record"`|录制选区|
|58|`recording_countdown_ready`|`src-tauri/src/commands.rs:4321`|架构替代|[app/src/session.rs](../app/src/session.rs) `set_countdown`|原生倒计时|
|59|`get_recording_state`|`src-tauri/src/commands.rs:4361`|原生实现|[app/src/session.rs](../app/src/session.rs) `status`|查询录制状态|
|60|`cancel_recording_flow`|`src-tauri/src/commands.rs:4368`|原生实现|[app/src/session.rs](../app/src/session.rs) `Command::Cancel`|取消准备或倒计时|
|61|`position_recording_controls`|`src-tauri/src/commands.rs:4569`|原生实现|[platform/macos/session.rs](../platform/macos/session.rs) `fn place`|贴近选区放置|
|62|`begin_recording`|`src-tauri/src/commands.rs:5097`|原生实现|[app/src/session.rs](../app/src/session.rs) `record(`|启动录制|
|63|`pause_recording`|`src-tauri/src/commands.rs:5324`|原生实现|[app/src/session.rs](../app/src/session.rs) `Command::Pause`|暂停|
|64|`resume_recording`|`src-tauri/src/commands.rs:5443`|原生实现|[app/src/session.rs](../app/src/session.rs) `Command::Pause`|继续|
|65|`stop_recording`|`src-tauri/src/commands.rs:5568`|原生实现|[app/src/session.rs](../app/src/session.rs) `Command::Finish`|停止并保存|
|66|`log_frontend_error`|`src-tauri/src/commands.rs:6190`|架构替代|[app/src/library.rs](../app/src/library.rs) `Diagnostics`|本地错误记录|
|67|`show_confirm_dialog`|`src-tauri/src/commands.rs:6229`|原生实现|[app/src/library/mac.rs](../app/src/library/mac.rs) `MessageDialog`|系统确认框|
|68|`mic_supported`|`src-tauri/src/commands.rs:6275`|原生实现|[app/src/session.rs](../app/src/session.rs) `native::inputs`|查询麦克风输入|
|69|`platform_capabilities`|`src-tauri/src/commands.rs:6297`|原生实现|[app/src/library/mac.rs](../app/src/library/mac.rs) `capabilities`|能力信息|
|70|`get_language`|`src-tauri/src/commands.rs:6324`|原生实现|[app/src/settings.rs](../app/src/settings.rs) `locale::current`|加载界面语言|
|71|`set_language`|`src-tauri/src/commands.rs:6329`|原生实现|[app/src/settings.rs](../app/src/settings.rs) `locale::set`|保存界面语言|
|72|`get_locale`|`src-tauri/src/commands.rs:6347`|原生实现|[app/src/library/mac.rs](../app/src/library/mac.rs) `kiri_locale`|读取系统区域|
|73|`get_shortcut_status`|`src-tauri/src/commands.rs:6392`|原生实现|[app/src/settings.rs](../app/src/settings.rs) `keys.registered`|显示未注册的快捷键|
|74|`retry_shortcut`|`src-tauri/src/commands.rs:6401`|原生实现|[app/src/settings.rs](../app/src/settings.rs) `keys.replace`|重试注册|
|75|`set_capture_shortcut_editing`|`src-tauri/src/commands.rs:6414`|架构替代|[app/src/settings.rs](../app/src/settings.rs) `get_settings`|编辑时暂停截图响应|
|76|`set_shortcut_editing`|`src-tauri/src/commands.rs:6419`|架构替代|[app/src/settings.rs](../app/src/settings.rs) `get_settings`|编辑时暂停全局动作|
|77|`set_capture_shortcut`|`src-tauri/src/commands.rs:6434`|原生实现|[app/src/settings.rs](../app/src/settings.rs) `set_shortcut`|设置截图键|
|78|`get_shortcut_settings`|`src-tauri/src/commands.rs:6446`|原生实现|[app/src/settings.rs](../app/src/settings.rs) `populate`|读取六组按键|
|79|`set_action_shortcut`|`src-tauri/src/commands.rs:6460`|原生实现|[app/src/settings.rs](../app/src/settings.rs) `bindings`|保存动作键|
|80|`reset_action_shortcut`|`src-tauri/src/commands.rs:6471`|原生实现|[app/src/settings.rs](../app/src/settings.rs) `get_key_target`|按动作或全部重置|
|81|`retry_action_shortcut`|`src-tauri/src/commands.rs:6479`|原生实现|[app/src/settings.rs](../app/src/settings.rs) `get_key_target`|按动作或全部重试|
|82|`open_settings`|`src-tauri/src/commands.rs:6491`|原生实现|[app/src/library.rs](../app/src/library.rs) `"settings"`|打开设置|
|83|`authorize_screenshot`|`src-tauri/src/commands.rs:6533`|原生实现|[app/src/library/mac.rs](../app/src/library/mac.rs) `CGRequestScreenCaptureAccess`|请求屏幕录制授权|
|84|`quit_app`|`src-tauri/src/commands.rs:6559`|原生实现|[app/src/commands.rs](../app/src/commands.rs) `quit_event_loop`|托盘退出|
|85|`get_recording_options`|`src-tauri/src/commands.rs:7222`|原生实现|[app/src/session.rs](../app/src/session.rs) `recording-native.json`|读取录制选项|
|86|`get_annotation_appearance`|`src-tauri/src/commands.rs:7232`|原生实现|[app/src/appearance.rs](../app/src/appearance.rs) `bind`|读取标注样式|
|87|`set_annotation_appearance`|`src-tauri/src/commands.rs:7242`|原生实现|[app/src/appearance.rs](../app/src/appearance.rs) `normalized`|规范化并保存样式|
|88|`set_recording_options`|`src-tauri/src/commands.rs:7258`|原生实现|[app/src/session.rs](../app/src/session.rs) `recording-native.json`|保存录制选项|
|89|`get_dock_visibility`|`src-tauri/src/dock_settings.rs:77`|原生实现|[app/src/settings.rs](../app/src/settings.rs) `set_dock`|读取 Dock 设置|
|90|`set_dock_visibility`|`src-tauri/src/dock_settings.rs:195`|原生实现|[app/src/library/mac.rs](../app/src/library/mac.rs) `kiri_dock`|设置 Dock 显示|
|91|`get_media_playback_origin`|`src-tauri/src/media_playback.rs:112`|架构替代|[app/src/movie/native.rs](../app/src/movie/native.rs) `kiri_video`|原生文件播放无需 HTTP 源|
|92|`list_microphone_devices`|`src-tauri/src/microphone/devices.rs:17`|原生实现|[app/src/session.rs](../app/src/session.rs) `native::inputs`|列出设备|
|93|`stop_microphone_check`|`src-tauri/src/microphone.rs:29`|原生实现|[app/src/session.rs](../app/src/session.rs) `stop.store`|结束音量测试|
|94|`microphone_check`|`src-tauri/src/microphone.rs:50`|原生实现|[app/src/session.rs](../app/src/session.rs) `native::meter`|启动音量测试|
|95|`get_ocr_provider_settings`|`src-tauri/src/ocr_commands.rs:42`|原生实现|[app/src/recognition/profiles.rs](../app/src/recognition/profiles.rs) `refresh`|读取服务商|
|96|`save_ocr_provider_profile`|`src-tauri/src/ocr_commands.rs:54`|原生实现|[app/src/recognition/profiles.rs](../app/src/recognition/profiles.rs) `profile-save`|保存配置和钥匙串引用|
|97|`delete_ocr_provider_profile`|`src-tauri/src/ocr_commands.rs:68`|原生实现|[app/src/recognition/profiles.rs](../app/src/recognition/profiles.rs) `profile-delete`|删除配置|
|98|`set_active_ocr_engine`|`src-tauri/src/ocr_commands.rs:83`|原生实现|[app/src/recognition/profiles.rs](../app/src/recognition/profiles.rs) `profile-active`|设置活动引擎|
|99|`prepare_ocr_request`|`src-tauri/src/ocr_commands.rs:97`|原生实现|[app/src/recognition.rs](../app/src/recognition.rs) `present`|准备预览|
|100|`recognize_prepared_ocr_local`|`src-tauri/src/ocr_commands.rs:162`|原生实现|[app/src/recognition.rs](../app/src/recognition.rs) `local`|本地识别|
|101|`recognize_prepared_ocr_remote`|`src-tauri/src/ocr_commands.rs:201`|原生实现|[app/src/recognition.rs](../app/src/recognition.rs) `remote`|逐图确认后请求远端|
|102|`cancel_prepared_ocr`|`src-tauri/src/ocr_commands.rs:293`|原生实现|[app/src/recognition.rs](../app/src/recognition.rs) `stop-ocr`|取消识别|
|103|`list_ocr_records`|`src-tauri/src/ocr_commands.rs:560`|原生实现|[app/src/library.rs](../app/src/library.rs) `ocr_text`|历史记录|
|104|`update_ocr_history_text`|`src-tauri/src/ocr_commands.rs:583`|原生实现|[app/src/recognition.rs](../app/src/recognition.rs) `restore-text`|编辑或还原历史文本|
|105|`recognize_asset_local`|`src-tauri/src/ocr_commands.rs:607`|原生实现|[app/src/recognition.rs](../app/src/recognition.rs) `fn asset`|本地识别素材|
|106|`prepare_ocr_history_request`|`src-tauri/src/ocr_commands.rs:650`|原生实现|[app/src/recognition.rs](../app/src/recognition.rs) `history`|载入历史图像和修订号|
|107|`cancel_ocr_history_request`|`src-tauri/src/ocr_commands.rs:692`|原生实现|[app/src/recognition.rs](../app/src/recognition.rs) `stop-ocr`|取消历史识别|
|108|`recognize_ocr_history_request`|`src-tauri/src/ocr_commands.rs:705`|原生实现|[app/src/recognition.rs](../app/src/recognition.rs) `replace_ocr_recognition`|确认后采用重新识别结果|
|109|`copy_history_text`|`src-tauri/src/ocr_commands.rs:825`|原生实现|[app/src/recognition.rs](../app/src/recognition.rs) `"copy"`|复制历史文本|
|110|`get_portal_shortcuts`|`src-tauri/src/portal_shortcuts.rs:65`|仅 Linux|—|Linux 门户查询|
|111|`update_portal_shortcuts`|`src-tauri/src/portal_shortcuts.rs:78`|仅 Linux|—|Linux 门户设置|
|112|`cancel_portal_shortcut_setup`|`src-tauri/src/portal_shortcuts.rs:150`|仅 Linux|—|Linux 门户取消|
|113|`scan_qr`|`src-tauri/src/qr_commands.rs:23`|原生实现|[app/src/work.rs](../app/src/work.rs) `qr::decode`|扫码|
|114|`cancel_qr`|`src-tauri/src/qr_commands.rs:206`|原生实现|[app/src/main.rs](../app/src/main.rs) `cancel.store`|取消扫码并丢弃迟到结果|
|115|`qr_action`|`src-tauri/src/qr_commands.rs:256`|原生实现|[app/src/recognition.rs](../app/src/recognition.rs) `"link"`|复制、确认打开或收藏|
|116|`list_qr_favorites`|`src-tauri/src/qr_commands.rs:355`|原生实现|[app/src/library.rs](../app/src/library.rs) `qr_text`|二维码收藏分区|
|117|`qr_favorite_action`|`src-tauri/src/qr_commands.rs:381`|原生实现|[app/src/recognition.rs](../app/src/recognition.rs) `"copy"`|收藏详情复制和打开，列表中复制图像或取消收藏|
|118|`get_screenshot_ocr_enabled`|`src-tauri/src/screenshot_ocr.rs:142`|原生实现|[app/src/settings.rs](../app/src/settings.rs) `set_index_ocr`|读取截图索引开关|
|119|`set_screenshot_ocr_enabled`|`src-tauri/src/screenshot_ocr.rs:151`|原生实现|[app/src/settings.rs](../app/src/settings.rs) `nativeIndex`|保存截图索引开关|
|120|`scroll_capture_status`|`src-tauri/src/scroll_capture.rs:451`|原生实现|[app/src/session.rs](../app/src/session.rs) `ScrollUpdate`|更新拼接状态|
|121|`move_scroll_capture_panel`|`src-tauri/src/scroll_capture.rs:470`|架构替代|[app/src/session.rs](../app/src/session.rs) `panel.show`|系统窗口标题栏拖动|
|122|`cancel_scroll_capture`|`src-tauri/src/scroll_capture.rs:505`|原生实现|[app/src/session.rs](../app/src/session.rs) `Command::Cancel`|取消长截图|
|123|`finish_scroll_capture`|`src-tauri/src/scroll_capture.rs:517`|原生实现|[app/src/session.rs](../app/src/session.rs) `Command::Finish`|完成长截图|
|124|`start_scroll_capture`|`src-tauri/src/scroll_capture.rs:579`|原生实现|[app/src/session.rs](../app/src/session.rs) `stitch`|逐帧拼接|
|125|`get_startup_settings`|`src-tauri/src/startup_settings.rs:49`|原生实现|[app/src/library.rs](../app/src/library.rs) `fn startup`|读取登录启动|
|126|`set_startup_enabled`|`src-tauri/src/startup_settings.rs:55`|原生实现|[app/src/library.rs](../app/src/library.rs) `"login"`|设置登录启动|
|127|`open_system_startup_settings`|`src-tauri/src/startup_settings.rs:64`|原生实现|[app/src/library.rs](../app/src/library.rs) `login-approval`|打开系统登录项|
|128|`take_pending_recovery`|`src-tauri/src/state.rs:1029`|原生实现|[app/src/library.rs](../app/src/library.rs) `RECOVERY`|读取一次性恢复提示|
|129|`download_app_update`|`src-tauri/src/updates.rs:60`|禁用|—|禁用上游下载|
|130|`install_app_update`|`src-tauri/src/updates.rs:93`|禁用|—|禁用上游安装|
|131|`open_project_page`|`src-tauri/src/updates.rs:142`|原生实现|[app/src/library/mac.rs](../app/src/library/mac.rs) `"project"`|打开分支项目|
|132|`is_portable_build`|`src-tauri/src/updates.rs:153`|架构替代|[app/src/library/mac.rs](../app/src/library/mac.rs) `非便携版`|macOS 应用包信息|
|133|`open_release_page`|`src-tauri/src/updates.rs:168`|原生实现|[app/src/library/mac.rs](../app/src/library/mac.rs) `"releases"`|打开分支发行页|
|134|`load_video_project`|`src-tauri/src/video_project_commands.rs:17`|原生实现|[app/src/library.rs](../app/src/library.rs) `load_video_project`|加载时间轴工程|
|135|`save_video_project`|`src-tauri/src/video_project_commands.rs:42`|原生实现|[app/src/movie/native.rs](../app/src/movie/native.rs) `save_video_project`|校验版本并保存工程|
