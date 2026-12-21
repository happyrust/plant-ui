//! 沿线测量方案。只有专业、参与测量的类别会改变求解范围。
use crate::branch_structure::{KINDS, Mode};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub enum LabelRange {
    #[default]
    Nearest,
    PerKind,
    All,
}
impl LabelRange {
    pub fn title(self) -> &'static str {
        match self {
            Self::Nearest => "仅标最近距离",
            Self::PerKind => "各类最近",
            Self::All => "沿线全部",
        }
    }
}

pub const PRESETS: [&str; 5] = [
    "综合土建净距",
    "墙柱净距",
    "楼板净距",
    "梁下净空",
    "相交风险",
];
pub const GROUPS: [&str; 3] = ["土建", "结构", "待核实"];

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub struct Rule {
    pub measure: bool,
    pub model: bool,
    pub label: bool,
}
impl Rule {
    pub fn change(&mut self, field: usize, checked: bool) {
        match field {
            0 => self.measure = checked,
            1 => self.model = checked,
            2 => {
                self.label = checked;
                if checked {
                    self.measure = true;
                    self.model = true;
                }
            }
            _ => return,
        }
        self.label &= self.measure && self.model;
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
pub struct Scope {
    pub measure_kinds: Vec<String>,
    pub disciplines: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct Settings {
    #[serde(default)]
    pub label_range: LabelRange,
    pub rules: [Rule; 6],
    pub disciplines: [bool; 3],
    pub transparency: u8,
    pub highlight: bool,
    pub merge: bool,
    pub warn: bool,
    pub intersections: bool,
    pub mode: Mode,
}

impl Default for Settings {
    fn default() -> Self {
        Self::preset(0)
    }
}

impl Settings {
    pub fn preset(index: usize) -> Self {
        Self {
            label_range: if index == 4 {
                LabelRange::All
            } else {
                LabelRange::Nearest
            },
            rules: std::array::from_fn(|i| {
                let enabled = match index {
                    1 => matches!(i, 0 | 1),
                    2 => matches!(i, 3 | 4),
                    3 => matches!(i, 2 | 3),
                    _ => true,
                };
                Rule {
                    measure: enabled,
                    model: enabled,
                    label: enabled,
                }
            }),
            disciplines: [true; 3],
            transparency: 80,
            highlight: true,
            merge: true,
            warn: true,
            intersections: index == 4,
            mode: Mode::Smart,
        }
    }

    pub fn scope(&self) -> Scope {
        Scope {
            measure_kinds: KINDS
                .iter()
                .zip(&self.rules)
                .filter(|(_, rule)| rule.measure)
                .map(|((key, _), _)| key.to_string())
                .collect(),
            disciplines: ["civil", "structure", "pending"]
                .into_iter()
                .zip(self.disciplines)
                .filter(|(_, on)| *on)
                .map(|(key, _)| key.to_string())
                .collect(),
        }
    }

    pub fn rule(&self, kind: &str, pending: bool, spec: i64) -> Option<Rule> {
        let index = if pending {
            2
        } else if spec == 5 {
            0
        } else if spec == 6 {
            1
        } else {
            return None;
        };
        if !self.disciplines[index] {
            return None;
        }
        Some(self.rules[KINDS.iter().position(|(k, _)| *k == kind)?])
    }

    pub fn valid(&self) -> bool {
        (30..=95).contains(&self.transparency)
            && self.rules.iter().all(|r| !r.label || r.measure && r.model)
    }
}

#[derive(Default, Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct Library {
    pub current: Settings,
    pub saved: Vec<(String, Settings)>,
}

impl Library {
    pub fn label(&self) -> &str {
        if let Some((name, _)) = self.saved.iter().find(|(_, s)| *s == self.current) {
            return name;
        }
        PRESETS
            .iter()
            .enumerate()
            .find(|(i, _)| Settings::preset(*i) == self.current)
            .map_or("自定义", |(_, name)| name)
    }

    pub fn save(&mut self, raw: &str) -> Result<(), &'static str> {
        let name = raw.trim();
        if name.is_empty() || name.chars().count() > 32 {
            return Err("请输入 1 至 32 个字符的方案名");
        }
        if PRESETS.contains(&name) || self.saved.iter().any(|(n, _)| n == name) {
            return Err("名称已存在，请换一个方案名");
        }
        self.saved.push((name.to_string(), self.current.clone()));
        Ok(())
    }

    pub fn valid(&self) -> bool {
        self.current.valid()
            && self
                .saved
                .iter()
                .all(|(name, s)| !name.trim().is_empty() && name.chars().count() <= 32 && s.valid())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn old_plan_defaults_to_nearest() {
        let mut raw = serde_json::to_value(Settings::preset(2)).unwrap();
        raw.as_object_mut().unwrap().remove("label_range");
        let restored: Settings = serde_json::from_value(raw).unwrap();
        assert_eq!(restored.label_range, LabelRange::Nearest);
        assert_eq!(restored.scope().measure_kinds, ["above", "below"]);
    }

    #[test]
    fn measured_and_reference_only_rules_are_independent() {
        let mut s = Settings::preset(1);
        s.rules[3].change(1, true);
        assert_eq!(s.scope().measure_kinds, ["wall", "column"]);
        assert!(!s.rules[3].measure && !s.rules[3].label);
        s.rules[3].change(2, true);
        assert!(s.rules[3].measure && s.rules[3].model);
        s.rules[3].change(1, false);
        assert!(!s.rules[3].label && s.rules[3].measure);
        s.disciplines = [true, false, false];
        assert!(s.rule("wall", false, 5).is_some());
        assert!(s.rule("wall", false, 6).is_none());
        assert!(s.rule("wall", true, 0).is_none());
        assert!(s.rule("unclassified", true, 5).is_none());
    }

    #[test]
    fn default_restore_keeps_saved_copy_and_rejects_invalid_settings() {
        let mut lib = Library {
            current: Settings::preset(3),
            ..Default::default()
        };
        lib.save("梁下").unwrap();
        assert!(lib.save("梁下").is_err());
        lib.current = Settings::default();
        assert_eq!(lib.saved[0].1.scope().measure_kinds, ["beam", "above"]);
        assert_eq!(lib.current.scope().measure_kinds.len(), 6);
        assert!(Settings::preset(4).intersections);
        lib.current.transparency = 0;
        assert!(!lib.valid());
    }
}
