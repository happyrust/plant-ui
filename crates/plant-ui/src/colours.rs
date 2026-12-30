//! Viewport-only palettes. Source records never store user colour choices.
use crate::{
    ColourScheme,
    colour_table::{pdms_colour_by_index, pdms_colour_hex},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    sync::OnceLock,
};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Hint {
    pub noun: String,
    pub rule_id: Option<String>,
    pub description: String,
}
#[derive(Debug, Clone, Default)]
pub struct Counts {
    pub total: usize,
    pub fallback: usize,
    pub missing: usize,
    pub pending: HashSet<String>,
    pub rules: HashMap<String, usize>,
}
pub const VERSION: u16 = 1;
pub const MAX_RULES: usize = 500;
pub const FIELDS: &[&str] = &[
    "owner_type",
    "purp",
    "zone_purp",
    "stru_purp",
    "iclass",
    "owner_iclass",
    "bran_owner_type",
    "prop_type",
    "prop_desc",
    "prop_subt",
    "hlcolo",
    "hullde",
    "hullpr",
    "rstyp",
    "femcol",
    "dtetyp",
    "upanel_hascln",
    "spmvoi",
    "ancestor_spmtyp",
    "ancestor_fcacwt",
    "ancestor_faaawt",
    "clgref_func",
];
pub const SCHEMES: [(ColourScheme, &str); 4] = [
    (ColourScheme::ByType, "按类型（旧版）"),
    (ColourScheme::Engineering, "工程银灰"),
    (ColourScheme::E3dDesign, "E3D 3.1 · Design"),
    (ColourScheme::E3dFactory, "E3D 单灰（旧版）"),
];
pub const ROLES: [&str; 3] = ["主选中", "次选中", "悬停"];
pub const DESIGN_ROLES: [u32; 3] = [0xff00ff, 0xff0000, 0x003eff];
pub fn rgb_text(rgb: u32) -> String {
    format!("#{rgb:06X}")
}
pub fn parse_colour(raw: &str) -> Option<u32> {
    let raw = raw.trim();
    if let Some(s) = raw.strip_prefix('#') {
        return (s.len() == 6 && s.bytes().all(|b| b.is_ascii_hexdigit()))
            .then(|| u32::from_str_radix(s, 16).ok())
            .flatten();
    }
    if let Ok(i) = raw.parse::<u16>() {
        return match i {
            288..=294 => Some(
                [
                    0xff00ff, 0x0000ff, 0xff3e00, 0xbc0000, 0xffff00, 0xbdbdbd, 0xffbe00,
                ][usize::from(i - 288)],
            ),
            1..=272 | 296 | 298..=300 | 302..=303 | 305..=365 => {
                pdms_colour_by_index(i).map(|v| v.2)
            }
            _ => None,
        };
    }
    if raw.is_empty() || raw.len() > 48 || !raw.bytes().all(|b| b.is_ascii_alphabetic()) {
        return None;
    }
    pdms_colour_hex(&raw.to_ascii_lowercase())
}
pub fn scheme_name(s: ColourScheme) -> &'static str {
    // SCHEMES 中的保留名用于校验旧副本，更新显示文案不能让已有同名副本失效。
    if s == ColourScheme::ByType {
        return "E3D 按类型";
    }
    SCHEMES
        .iter()
        .find(|(c, _)| *c == s)
        .map_or("未知", |v| v.1)
}

// Each row is OR of ANDs. The only operators available to users are data comparisons.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rule {
    pub id: String,
    pub name: String,
    pub types: Vec<String>,
    pub when: Vec<Vec<[String; 3]>>,
    pub colour: String,
    pub translucency: u8,
    pub edges: bool,
    #[serde(default)]
    pub disabled: bool,
}
impl Rule {
    pub fn simple(id: &str, name: &str, types: &str, colour: &str) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            types: types.split_whitespace().map(String::from).collect(),
            when: vec![],
            colour: colour.into(),
            translucency: 0,
            edges: true,
            disabled: false,
        }
    }
    pub fn valid(&self) -> Result<(), String> {
        if self.id.is_empty()
            || self.id.len() > 120
            || !self
                .id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        {
            return Err("规则标识无效".into());
        }
        if !valid_name(&self.name) {
            return Err("规则名应为 1 至 64 个字符".into());
        }
        if self.types.is_empty()
            || self.types.len() > 64
            || self.types.iter().any(|s| {
                s.is_empty()
                    || s.len() > 32
                    || !s
                        .bytes()
                        .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == b'_')
            })
        {
            return Err("构件类型使用大写字母、数字或下划线".into());
        }
        if self.when.len() > 16
            || self.when.iter().any(|group| {
                group.is_empty()
                    || group.len() > 8
                    || group.iter().any(|[field, op, value]| {
                        !FIELDS.contains(&field.as_str())
                            || !matches!(op.as_str(), "eq" | "ne" | "contains")
                            || value.len() > 128
                            || value.chars().any(char::is_control)
                    })
            })
        {
            return Err("条件字段、比较方式或数量无效".into());
        }
        if self.colour.len() > 48 || self.translucency > 100 || parse_colour(&self.colour).is_none()
        {
            return Err("颜色或透明度无效".into());
        }
        Ok(())
    }
    /// Only unresolved alternatives can explain an unknown result. Ignore
    /// missing terms in groups that another term already disproves.
    pub fn missing_fields<'a>(&'a self, f: &Facts) -> Vec<&'a str> {
        if self.matches(f).is_some() {
            return vec![];
        }
        let mut missing = Vec::new();
        for group in &self.when {
            if Self::group_matches(group, f).is_none() {
                for [field, _, _] in group {
                    if !f.attributes.contains_key(field) && !missing.contains(&field.as_str()) {
                        missing.push(field.as_str());
                    }
                }
            }
        }
        missing
    }
    fn group_matches(group: &[[String; 3]], f: &Facts) -> Option<bool> {
        let mut unknown = false;
        for [field, op, want] in group {
            let Some(value) = f.attributes.get(field) else {
                unknown = true;
                continue;
            };
            let v = value.trim();
            let pass = match op.as_str() {
                "eq" => v.eq_ignore_ascii_case(want.trim()),
                "ne" => !v.eq_ignore_ascii_case(want.trim()),
                "contains" => v.to_ascii_uppercase().contains(&want.to_ascii_uppercase()),
                _ => false,
            };
            if !pass {
                return Some(false);
            }
        }
        if unknown { None } else { Some(true) }
    }
    fn matches(&self, f: &Facts) -> Option<bool> {
        if self.when.is_empty() {
            return Some(true);
        }
        let mut maybe = false;
        for group in &self.when {
            match Self::group_matches(group, f) {
                Some(true) => return Some(true),
                None => maybe = true,
                Some(false) => {}
            }
        }
        if maybe { None } else { Some(false) }
    }
}
fn valid_name(s: &str) -> bool {
    !s.trim().is_empty() && s.chars().count() <= 64 && !s.chars().any(char::is_control)
}
pub fn defaults(base: ColourScheme) -> &'static [Rule] {
    static DESIGN: OnceLock<Vec<Rule>> = OnceLock::new();
    static ENGINEERING: OnceLock<Vec<Rule>> = OnceLock::new();
    match base{
        ColourScheme::E3dDesign=>DESIGN.get_or_init(||serde_json::from_str(include_str!("colours/design.json")).expect("validated Design colour pack")),
        ColourScheme::Engineering=>ENGINEERING.get_or_init(||[
            ("pipe","管道与连接件","PIPE BRAN TUBI ELBO BEND TEE CROS REDU CAP COUP OLET WELD PCOM FTUB TEES FLAN GASK VALV","lightgrey"),
            ("support","支吊架与管夹","PCLA SUPPO SUPP SCTN GENSEC","tan"),
            ("tray","托盘与桥架","CTRAY TRAY CTSTRA","green"),
            ("instrument","仪表","INST","#E6B942"),
            ("rod","吊杆","HROD HELE","royalblue"),
            ("hanger","吊架附件","HANG PFIT","orangered"),
            ("panel","面板","PANE PANEL","lightblue"),
            ("equipment","设备","EQUI","gold"),
            ("structure","结构","STRU","#19B8F1"),
            ("wall","墙体","WALL STWALL GWALL","#969696"),
        ].into_iter().map(|(id,n,t,c)|Rule::simple(&format!("eng.{id}"),n,t,c)).collect()),
        _=>&[],
    }
}
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Facts {
    pub attributes: BTreeMap<String, String>,
    /// Only provided for an already resolved DrawList override, not a template.
    pub explicit_rgb: Option<[u8; 3]>,
    /// Validated drawable parent, not the UI selection group.
    pub inherited_type: Option<String>,
    pub room_shell: Option<bool>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    pub version: u16,
    #[serde(default = "pack_version")]
    pub base_version: String,
    pub id: u64,
    pub name: String,
    pub base: ColourScheme,
    pub changes: Vec<Rule>,
    pub order: Vec<String>,
    pub states: [Option<String>; 3],
}
fn pack_version() -> String {
    "design-3.1.9.0-engineering-1".into()
}
impl Profile {
    pub fn builtin(base: ColourScheme) -> Self {
        Self {
            version: VERSION,
            base_version: pack_version(),
            id: 0,
            name: scheme_name(base).into(),
            base,
            changes: vec![],
            order: vec![],
            states: Default::default(),
        }
    }
    pub fn rules(&self) -> Vec<&Rule> {
        let original = defaults(self.base);
        let mut table: HashMap<&str, &Rule> = original
            .iter()
            .chain(&self.changes)
            .map(|r| (r.id.as_str(), r))
            .collect();
        self.order
            .iter()
            .map(String::as_str)
            .chain(original.iter().chain(&self.changes).map(|r| r.id.as_str()))
            .filter_map(|id| table.remove(id))
            .collect()
    }
    pub fn put(&mut self, rule: Rule) {
        let position = self.changes.iter().position(|c| c.id == rule.id);
        if defaults(self.base).contains(&rule) {
            if let Some(i) = position {
                self.changes.remove(i);
            }
        } else if let Some(i) = position {
            // Editing an imported custom rule must not silently lower its priority.
            self.changes[i] = rule;
        } else {
            self.changes.push(rule);
        }
    }
    pub fn validate(&self) -> Result<(), String> {
        if self.version != VERSION || self.base_version != pack_version() {
            return Err("不支持的配色版本".into());
        }
        if !valid_name(&self.name) {
            return Err("方案名称应为 1 至 64 个字符".into());
        }
        if !matches!(
            self.base,
            ColourScheme::Engineering | ColourScheme::E3dDesign
        ) {
            return Err("请基于工程银灰或 Design 创建方案".into());
        }
        if self.changes.len() > MAX_RULES || self.order.len() > MAX_RULES {
            return Err("规则数量超过 500 条".into());
        }
        let mut keys = HashSet::new();
        for r in &self.changes {
            r.valid()?;
            if !keys.insert(&r.id)
                || (!r.id.starts_with("user.") && !defaults(self.base).iter().any(|d| d.id == r.id))
            {
                return Err("存在重复或未知的规则标识".into());
            }
        }
        let resolved = self.rules();
        if resolved.len() > MAX_RULES
            || (!self.order.is_empty()
                && (self.order.len() != resolved.len()
                    || !self.order.iter().zip(resolved).all(|(a, b)| a == &b.id)))
        {
            return Err("排序重复、不完整或包含未知规则".into());
        }
        if self
            .states
            .iter()
            .flatten()
            .any(|c| c.len() > 48 || parse_colour(c).is_none())
        {
            return Err("状态色无效".into());
        }
        Ok(())
    }
    pub fn import(s: &str) -> Result<Self, String> {
        if s.len() > 1024 * 1024 {
            return Err("文件不能超过 1 MiB".into());
        }
        let p: Self = serde_json::from_str(s).map_err(|e| format!("无法导入方案：{e}"))?;
        p.validate()?;
        Ok(p)
    }
}
#[derive(Default, Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Profiles {
    pub active: Option<u64>,
    pub items: Vec<Profile>,
}
impl Profiles {
    pub fn selected(&self, base: ColourScheme) -> Option<&Profile> {
        self.items
            .iter()
            .find(|p| Some(p.id) == self.active && p.base == base)
    }
    pub fn insert(&mut self, mut p: Profile) {
        p.id = (1..)
            .find(|i| !self.items.iter().any(|v| v.id == *i))
            .unwrap();
        let taken = |candidate: &str| {
            let key = candidate.trim().to_lowercase();
            self.items
                .iter()
                .any(|v| v.name.trim().to_lowercase() == key)
                || SCHEMES.iter().any(|(_, name)| name.to_lowercase() == key)
        };
        p.name = p.name.trim().to_owned();
        if taken(&p.name) {
            let stem = p.name.chars().take(54).collect::<String>();
            p.name = (1..)
                .map(|i| format!("{stem} · {i}"))
                .find(|name| !taken(name))
                .unwrap();
        }
        self.active = Some(p.id);
        self.items.push(p);
    }
    pub fn validate(&self) -> Result<(), String> {
        let mut ids = HashSet::new();
        let mut names = HashSet::new();
        for p in &self.items {
            p.validate()?;
            if p.id == 0
                || !ids.insert(p.id)
                || !names.insert(p.name.trim().to_lowercase())
                || SCHEMES
                    .iter()
                    .any(|(_, n)| n.eq_ignore_ascii_case(p.name.trim()))
            {
                return Err("方案名称或标识重复".into());
            }
        }
        if self.active.is_some_and(|i| !ids.contains(&i)) {
            return Err("当前配色方案不存在".into());
        }
        Ok(())
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Rule(usize),
    Inherited(usize),
    Explicit,
    Missing(usize),
    Fallback,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Paint {
    pub rgba: [u8; 4],
    pub edges: bool,
    pub source: Source,
}
#[derive(Debug, Clone)]
pub struct Palette {
    pub profile: Profile,
    rows: Vec<(Rule, [u8; 4])>,
    by_type: HashMap<String, Vec<usize>>,
    pub states: [Option<u32>; 3],
}
impl Palette {
    pub fn compile(profile: Profile) -> Self {
        let mut by_type = HashMap::<String, Vec<usize>>::new();
        let mut rows = vec![];
        for r in profile.rules() {
            let Some(rgb) = parse_colour(&r.colour) else {
                continue;
            };
            if !r.disabled {
                for t in &r.types {
                    by_type.entry(t.clone()).or_default().push(rows.len())
                }
            }
            let [_, red, green, blue] = rgb.to_be_bytes();
            let alpha = ((u32::from(100_u8.saturating_sub(r.translucency)) * 255 + 50) / 100) as u8;
            rows.push((r.clone(), [red, green, blue, alpha]));
        }
        let states = std::array::from_fn(|i| {
            profile.states[i]
                .as_deref()
                .and_then(parse_colour)
                .or_else(|| (profile.base == ColourScheme::E3dDesign).then_some(DESIGN_ROLES[i]))
        });
        Self {
            profile,
            rows,
            by_type,
            states,
        }
    }
    pub fn row(&self, index: usize) -> Option<&Rule> {
        self.rows.get(index).map(|r| &r.0)
    }
    pub fn candidates(&self, noun: &str) -> &[usize] {
        self.by_type.get(noun).map_or(&[], Vec::as_slice)
    }
    pub fn resolve(&self, noun: &str, facts: &Facts, original: [u8; 4]) -> Paint {
        let mut paint = Paint {
            rgba: original,
            edges: true,
            source: Source::Fallback,
        };
        let design = self.profile.base == ColourScheme::E3dDesign;
        let norm;
        let noun = noun.trim();
        let noun = if noun.bytes().any(|b| b.is_ascii_lowercase()) {
            norm = noun.to_ascii_uppercase();
            &norm
        } else {
            noun
        };
        if design {
            paint.rgba[..3].copy_from_slice(if matches!(noun, "PCLA" | "SUPPO" | "SUPP") {
                &[188, 141, 125]
            } else {
                &[189; 3]
            });
        }
        if let Some(c) = facts.explicit_rgb {
            paint.rgba[..3].copy_from_slice(&c);
            paint.source = Source::Explicit;
            return paint;
        }
        for (kind, inherited) in [
            (Some(noun), false),
            (facts.inherited_type.as_deref().filter(|_| design), true),
        ] {
            let Some(kind) = kind else { continue };
            for &i in self.candidates(kind) {
                let (ref r, mut rgba) = self.rows[i];
                match r.matches(facts) {
                    Some(false) => continue,
                    None => {
                        paint.source = Source::Missing(i);
                        return paint;
                    }
                    Some(true) => {
                        rgba[3] = rgba[3].min(original[3]);
                        return Paint {
                            rgba,
                            edges: r.edges,
                            source: if inherited {
                                Source::Inherited(i)
                            } else {
                                Source::Rule(i)
                            },
                        };
                    }
                }
            }
        }
        paint
    }
}
#[cfg(test)]
mod tests;
