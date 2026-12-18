# Plant UI 界面开发指南

[已批准的 R45–R48 方案](../plans/2026-12-17-plant-ui-system-r45.md) · 2026-12-17

规则用于新增和修改的界面。尺寸和性能指标为待验证目标。修改规范时同步更新示例、调用方和回归清单。

- [三维工作台与布局恢复](workbench.md)
- [基础视觉](foundations.md)
- [组件和模板](components.md)
- [页面清册、SolidCraft 对照和画廊复跑](inventory.md)
- [交互协议](interactions.md)
- [验收与发布](acceptance.md)
- [变更与例外](exceptions.md)

## 合入前检查

在仓库根目录运行下列命令。离线分支可以将 origin/master 换成已核实的基准提交。

```powershell
python -B scripts/test_ui_guidelines.py
python -B scripts/check-ui-guidelines.py --base origin/master
python -B scripts/build-web-font.py --check
```

第一项验证检查器自身。第二项检查文档、清册、链接和 PR 模板，并检查两个 UI crate 新增的 Rust 行，包括工作区内尚未跟踪的源码。CI 对 PR 使用目标分支的提交，对推送使用更新前的提交。省略 `--base` 时只核对文档并统计全仓匹配。

F02 检查覆盖 Color32 直接配色、FontId 构造及常见字号字面量。主题角色定义、透明占位与已登记的图标绘制除外。全仓旧匹配只报告数量。多行表达式、宏展开、对比度、文本裁切和交互效果仍由复审和实测覆盖。
