# R45–R48 页面清册

[返回开发指南](index.md) · 适用 Web 与 Windows 桌面。入口均从工作台开始。每次交付的截图与测试报告放在对应发布证据包，仓库只保留可复跑的入口。组件样例用 C 编号，业务验收用 T 编号。

|版本|页面及源码|原有交互 → 复用组件|亮暗对照或复跑入口|缺失状态及处理|责任角色|验收|
|---|---|---|---|---|---|---|
|R45|[组件画廊](../../crates/plant-ui-app/src/gallery.rs)|孤立示例 → C01–C10|desktop/C01.png、C01@dark.png，依次至 C10|固定样例，业务权限另测|UI|T06|
|R45|[选中浮条](../../crates/plant-ui/src/workbench/selection_toolbar.rs)|常驻栏 → C05、C10|单选和多选，切换明暗|投影无效、离屏、测量和高度不足时让出画布，保留菜单|三维|T01、T02、T03、T04|
|R45|[模型树](../../crates/plant-ui/src/workbench/tree.rs)|节点列表 → C02、C03、C09|Ctrl+F 筛选、撤销筛选，两主题|已加载范围提示、无匹配可转项目搜索，失败重连|数据浏览|T07、T11|
|R45|[属性](../../crates/plant-ui/src/workbench/props.rs)|固定键值列 → C03、C04、C06|拖列、切主项，切换明暗|混合值只读，缺项与受限分离，导出排除受限项|数据浏览|T02、T08、T09|
|R46|[功能区和命令](../../crates/plant-ui/src/workbench/ribbon.rs)|静态菜单 → C01、C05|选择管道、设备、房间或多项，进入测量，切换明暗|不可用命令给原因，无工具时撤下上下文页|UI|T03、T10|
|R46|[视图与测距](../../crates/plant-ui/src/workbench/view3d.rs)|固定视图 → C05、C10|正交、透视、命名视图与测量分轴，切换明暗|空白点击不覆盖读数，第三个有效点开始下一组|三维|T04、T05、T12|
|R47|[工作空间](../../crates/plant-ui/src/workbench/workspace.rs)|固定分栏 → C06|三维设计、模型审查、数据管理，明暗窗口缩放|非法配置恢复默认，未知版本保留，窄窗临时降级|UI|T06、T13|
|R48|[设置](../../crates/plant-ui/src/settings/window.rs)、[快捷键](../../crates/plant-ui/src/settings/shortcuts.rs)|设置表单 → C02、C08|预览主题、重绑、取消与应用|保留键与冲突说明，输入法组合时跳过派发|UI|T10、T13|
|R48|[通知与队列](../../crates/plant-ui/src/task_queue.rs)|任务列表 → C07、C09|铃铛、筛选、打开日志，两主题|区分未监视、不可用与无任务，仅可重试项启用|任务|T11、T14|
|R48|[项目和搜索](../../crates/plant-ui/src/project_picker.rs)、[登录状态](../../crates/plant-ui/src/workbench/chrome.rs)|项目选择与会话入口 → C02、C05、C09|项目菜单、用户菜单与 Ctrl+K，两主题|匿名状态、连接失败和保留搜索重试，鉴权交由服务|接入|T01、T10、T11|
|R48|[提资](../../crates/plant-ui/src/data_handover.rs)、[发布](../../crates/plant-ui/src/data_publish.rs)、[手动发布](../../crates/plant-ui/src/manual_data_publish.rs)|分散任务窗 → C07、C08、C09|desktop/s15.png 与 s15@dark.png，附导入、检查、等待及失败样例|服务不支持或条件缺失时禁止提交，真发布须查回执|数据交付|T06、T11|
|R48|[模型更新](../../crates/plant-ui/src/model_update.rs)、[增量查看](../../crates/plant-ui/src/increment_view.rs)|独立任务窗 → C02、C07、C08|模型更新、增量记录 → 增量筛选，两主题|旧服务缺接口显示升级提示，独立服务对拍分页和时间窗口|任务|T10、T11|
|R48|[房间浏览](../../crates/plant-ui/src/room_browser.rs)|表格 → C03、C06、C09|房间浏览正常宽和窄栏，两主题|重连立即移除旧结果，失败提供恢复路径|空间|T06、T11|
|R48|[虚拟孔洞与导入](../../crates/plant-ui/src/workbench/virtual_holes.rs)|预览与导入 → C07、C08、C09|虚拟孔洞 → 导入和预览，两主题|区分空预览、映射失败和可重试项|空间|T06、T11|

## 参照 SolidCraft 的实现

核对版本为 SolidCraft `149c449d3a5c`。工作区功能区的参考文件为 `render_workspace_ribbon.rs` 和 `crates/ui-kit/src/ribbon.rs`。Plant UI 用 `Tool` 描述操作和目标，在工作空间中保存分组顺序，临时上下文不替换用户选定的主标签。树右键的定位目标可以与属性主项不同，批量操作保留选择范围。

设置中的按键录制参考 `crates/ui-egui/src/prefs/fields/shortcuts.rs`、`shortcut_box.rs` 和 `crates/ui-kit/src/shortcuts.rs`。Plant UI 把有效组合键保存在 Bindings，命令、工具提示和帮助从同一个绑定读取。工作台和三维视口共享冲突范围，设置弹窗独占焦点。Windows 客户端与 Web 保留系统和浏览器的常用组合键。

## 样例与验收方法

从仓库根目录运行 `cargo run --locked -p rs-plant --bin rs-plant -- --gallery=C03-compact@dark`。去掉 `@dark` 看亮色，去掉 `-compact` 看标准密度。提资使用 `--gallery=s15`、`s15-import`、`s15-stuck`、`s15-unsupported`，同样支持 `@dark`。画廊不发送业务请求。实站验证须另记构建、窗口、数据、目标参考号、操作结果和失败证据。

新增页面时补齐上表七列。验收编号按[验收矩阵](acceptance.md)填写。截图入口表示复现步骤，是否实际执行以对应版本的验收报告为准。
