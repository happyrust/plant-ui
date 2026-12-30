//! 按现有工具顺序组成连续分组。先缩小按钮，再折叠较宽的组，最后把尾部组放进更多菜单。
use super::Tool;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub(super) enum Mode {
    #[default]
    Expanded,
    Compact,
    Tabs,
}

impl Tool {
    pub(super) fn section(self, view: bool) -> &'static str {
        use Tool::*;
        if view {
            match self {
                Select | Focus | Reveal => return "对象",
                Show | Hide | Isolate | All | HideAll => return "可见性",
                Distance | Dimensions | SpatialQuery => return "分析",
                Browse | Properties | MorePanels => return "面板",
                _ => {}
            }
        }
        match self {
            Select | Reveal => "对象",
            Floating | Docked | Hybrid | Classic | Reset => "布局",
            MorePanels => "面板",
            Browse | RoomTree | Pbs | Spool => "浏览器",
            Show | Hide => "可见性",
            Focus | Properties => "所选对象",
            Fit | Projection | SpatialQuery | Isolate => "视口",
            All | HideAll => "全局显示",
            Stats => "性能",
            SupportCalculation => "专项工具",
            Measure(m) if m.panel() => "专项工具",
            Measure(m) if m.service() => "管道测量",
            Measure(crate::measurement::Tool::Shortest | crate::measurement::Tool::Surface | crate::measurement::Tool::Objects) => "最近距离",
            Measure(_) => "基础测量",
            Access(_) => "工程净空",
        MeasureHistory => "管理",
            Distance | Drawing | Dimensions | ClearDimensions => "测量与标注",
            Rooms => "房间",
            Refresh | Update => "同步",
            Tasks | Jobs | Records => "任务与记录",
            Holes | Import => "虚拟孔洞",
            Publish | Check => "三维数据提资",
            Manual => "手动创建",
            Project | Monitor => "项目",
            Console | Logs => "诊断",
            Settings | Theme | Help => "首选项与帮助",
        }
    }

    pub(super) fn short_label(self, label: &'static str) -> &'static str {
        match self {
            Self::Measure(crate::measurement::Tool::PipeWall) => "管至墙柱",
            Self::Measure(crate::measurement::Tool::Centers) => "管间距",
            Self::Measure(crate::measurement::Tool::Wall) => "构件至墙",
            Self::Measure(crate::measurement::Tool::Objects) => "构件最近",
            Self::Reveal => "树定位",
            Self::Show => "显示",
            Self::Hide => "隐藏",
            _ => label,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(super) struct Panel<'a> {
    pub(super) title: &'static str,
    pub(super) tools: &'a [Tool],
    pub(super) folded: bool,
}

#[derive(Debug, Clone)]
pub(super) struct Plan<'a> {
    pub(super) panels: Vec<Panel<'a>>,
    pub(super) shown: usize,
    pub(super) button_width: f32,
}

pub(super) const FOLD: f32 = 76.;
pub(super) const MORE: f32 = 46.;
pub(super) const GAP: f32 = 15.;

impl Panel<'_> {
    pub(super) fn width(&self, button_width: f32) -> f32 {
        if self.folded {
            FOLD
        } else {
            button_width * self.tools.len() as f32
        }
    }
}

impl<'a> Plan<'a> {
    fn required(&self) -> f32 {
        let rows = &self.panels[..self.shown];
        let tools = rows.iter().map(|p| p.width(self.button_width)).sum::<f32>();
        let gap = GAP * rows.len().saturating_sub(1) as f32;
        tools
            + gap
            + if self.shown < self.panels.len() {
                MORE
            } else {
                0.
            }
    }

    pub(super) fn fit(
        tools: &'a [Tool],
        view: bool,
        available: f32,
        mode: Mode,
        large: bool,
    ) -> Self {
        let panels: Vec<_> = tools
            .chunk_by(|a, b| a.section(view) == b.section(view))
            .map(|tools| Panel {
                title: tools[0].section(view),
                tools,
                folded: false,
            })
            .collect();
        let (ideal, min) = match mode {
            Mode::Expanded => (if large { 80. } else { 66. }, 58.),
            Mode::Compact => (if large { 46. } else { 40. }, 34.),
            Mode::Tabs => (0., 0.),
        };
        // Measurement has more commands than the original tabs. Keep its
        // compact, icon-only presentation available before folding groups.
        let min=if tools.iter().any(|v|matches!(v,Tool::Measure(_))) { 34_f32.min(min) }else{min};
        let mut plan = Self {
            shown: panels.len(),
            panels,
            button_width: ideal,
        };
        let extra = plan.required() - available;
        if extra > 0. && !tools.is_empty() {
            plan.button_width = (ideal - extra / tools.len() as f32).floor().max(min);
        }
        while plan.required() > available && plan.shown > 0 {
            if let Some(panel) = plan.panels[..plan.shown]
                .iter_mut()
                .filter(|p| !p.folded && p.width(plan.button_width) > FOLD)
                .max_by_key(|p| p.tools.len())
            {
                panel.folded = true;
            } else {
                plan.shown -= 1;
            }
        }
        plan
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workbench::ribbon::GROUPS;
    #[test]
    fn all_widths_keep_every_command_in_order_and_fit() {
        for (i, &tools) in GROUPS.iter().enumerate() {
            for mode in [Mode::Expanded, Mode::Compact] {
                for large in [false, true] {
                    for width in (48..1400).step_by(7) {
                        let plan = Plan::fit(tools, i == 1, width as f32, mode, large);
                        assert!(plan.required() <= width as f32, "{width} {plan:?}");
                        let all = plan
                            .panels
                            .iter()
                            .flat_map(|p| p.tools.iter().copied())
                            .collect::<Vec<_>>();
                        assert_eq!(all, tools);
                        if width >= if i == 1 { 1100 } else { 800 } {
                            assert_eq!(plan.shown, plan.panels.len());
                            assert!(plan.panels.iter().all(|p| !p.folded));
                        }
                    }
                }
            }
        }
    }
    #[test]
    fn reordered_and_empty_tabs_are_stable() {
        use Tool::*;
        let custom = [Browse, Focus, Hide, RoomTree];
        let plan = Plan::fit(&custom, false, 205., Mode::Expanded, false);
        assert_eq!(plan.panels.len(), 4);
        assert!(plan.shown < plan.panels.len());
        assert!(
            Plan::fit(&[], false, 0., Mode::Expanded, false)
                .panels
                .is_empty()
        );
        assert!(
            Plan::fit(
                &[Browse, RoomTree, Pbs, Spool],
                false,
                90.,
                Mode::Expanded,
                false
            )
            .panels[0]
                .folded
        );
    }
}
