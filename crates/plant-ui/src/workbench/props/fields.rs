//! 摘要和完整属性共用一次去重、筛选和权限判断。摘要只借原始行，不改变编辑键和原值。
use crate::vm::{PropRowVm, PropsDataVm};

const PIPE_FIELDS: [&str; 4] = ["BORE", "PRES", "TEMP", "PSPE"];
pub(super) const LIMIT: usize = 4;

pub(super) fn caption(code: &str) -> Option<&'static str> {
    match code {
        "BORE" => Some("公称通径"),
        "PRES" => Some("压力"),
        "TEMP" => Some("温度"),
        "PSPE" => Some("管道等级"),
        "DESC" => Some("描述"),
        "OWNER" => Some("上级"),
        _ => None,
    }
}

pub(super) struct Fields<'a> {
    pub groups: [Vec<&'a PropRowVm>; 4],
    pub total: usize,
    pub count: usize,
}

impl<'a> Fields<'a> {
    pub fn collect(data: &'a PropsDataVm, pins: &[String], needle: &str) -> Self {
        let mut seen = std::collections::HashSet::new();
        let mut groups: [Vec<&PropRowVm>; 4] = Default::default();
        for (i, group) in [&data.common, &data.attrs, &data.udas]
            .into_iter()
            .enumerate()
        {
            for row in group {
                if !seen.insert(&row.attr) {
                    continue;
                }
                if !super::matches_field(row, needle) {
                    continue;
                }
                let target = if pins.contains(&row.attr) { 0 } else { i + 1 };
                groups[target].push(row);
            }
        }
        let count = groups.iter().map(Vec::len).sum();
        Self {
            groups,
            total: seen.len(),
            count,
        }
    }

    pub fn summary(&self, pins: &[String], pipe: bool) -> Vec<&'a PropRowVm> {
        let mut result: Vec<&PropRowVm> = Vec::with_capacity(LIMIT);
        let pinned = pins
            .iter()
            .filter_map(|attr| self.groups[0].iter().copied().find(|row| &row.attr == attr));
        let standard = PIPE_FIELDS
            .into_iter()
            .filter(move |_| pipe)
            .filter_map(|code| self.groups[2].iter().copied().find(|row| row.attr == code));
        // 未设值的置顶项仍是用户关心的字段。其他字段优先填充有值的行。
        let available = self.groups[1..].iter().flatten().copied();
        for row in pinned
            .chain(standard.filter(|row| present(row)))
            .chain(available.clone().filter(|row| present(row)))
            .chain(available)
        {
            if !row.restricted() && !result.iter().any(|r| r.attr == row.attr) {
                result.push(row);
                if result.len() == LIMIT {
                    break;
                }
            }
        }
        result
    }
}

pub(super) fn present(row: &PropRowVm) -> bool {
    !row.muted && !row.value.trim().is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vm::PropKind;

    fn row(attr: &str, value: &str) -> PropRowVm {
        PropRowVm {
            key: attr.into(),
            attr: attr.into(),
            value: value.into(),
            kind: PropKind::ReadOnly,
            muted: value == "unset",
        }
    }

    fn fixture() -> PropsDataVm {
        PropsDataVm {
            noun: "PIPE".into(),
            common: vec![row("TYPE", "PIPE"), row("NAME", "/P-101")],
            attrs: vec![
                row("PSPE", "/A1A"),
                row("PRES", "0.6 MPa"),
                row("BORE", "150 mm"),
                row("TEMP", "35 °C"),
                row("BORE", "999 mm"),
            ],
            udas: vec![
                row(":CLASS", "A"),
                row(":SECRET", "hidden"),
                row(":UNSET", "unset"),
            ],
            ..Default::default()
        }
    }

    #[test]
    fn floating_pipe_prefers_engineering_fields_and_keeps_first_raw_value() {
        let data = fixture();
        let fields = Fields::collect(&data, &[], "");
        let rows = fields.summary(&[], true);
        assert_eq!(fields.total, 9);
        assert_eq!(fields.count, fields.total);
        assert_eq!(
            rows.iter().map(|r| &*r.attr).collect::<Vec<_>>(),
            PIPE_FIELDS
        );
        assert_eq!(rows[0].value, "150 mm");
    }

    #[test]
    fn pins_win_in_user_order_without_duplicates_or_secrets() {
        let data = fixture();
        let pins = [":SECRET", ":CLASS", "TEMP", ":UNSET", "UNKNOWN", "TEMP"].map(String::from);
        let fields = Fields::collect(&data, &pins, "");
        let rows = fields.summary(&pins, true);
        assert_eq!(
            rows.iter().map(|r| &*r.attr).collect::<Vec<_>>(),
            [":CLASS", "TEMP", ":UNSET", "BORE"]
        );
        assert!(rows[2].muted);
        assert_eq!(Fields::collect(&data, &pins, "hidden").count, 0);
    }

    #[test]
    fn non_pipe_prefers_existing_order_and_filter_reaches_all_groups() {
        let data = fixture();
        let fields = Fields::collect(&data, &[], "");
        assert_eq!(
            fields
                .summary(&[], false)
                .iter()
                .map(|r| &*r.attr)
                .collect::<Vec<_>>(),
            ["TYPE", "NAME", "PSPE", "PRES"]
        );
        for (query, group) in [("名称", 1), ("公称通径", 2), ("0.6 mpa", 2), (":class", 3)] {
            let mut data = data.clone();
            data.common[1].key = "名称".into();
            let fields = Fields::collect(&data, &[], query);
            assert_eq!((fields.count, fields.groups[group].len()), (1, 1));
        }
    }

    #[test]
    fn partial_pipe_never_synthesizes_missing_fields() {
        let data = PropsDataVm {
            attrs: vec![row("PRES", "无权限"), row("BORE", "0"), row("DESC", "R101")],
            ..Default::default()
        };
        let fields = Fields::collect(&data, &[], "");
        let rows = fields.summary(&[], true);
        assert_eq!(
            rows.iter().map(|r| &*r.value).collect::<Vec<_>>(),
            ["0", "R101"]
        );
    }
}
