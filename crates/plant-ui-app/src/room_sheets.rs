use super::*;
use plant_ui::room_browser::{Contents, Unit};
use rust_xlsxwriter::Worksheet;

pub(crate) struct Report {
    pub rows: Vec<Row>,
    pub loaded: Vec<Contents>,
}

fn table<'a>(
    book: &'a mut Workbook,
    name: &str,
    fields: &[(&str, u16)],
    n: usize,
) -> Result<&'a mut Worksheet> {
    anyhow::ensure!(n < 1_048_576, "{name}超过 Excel 行数上限，请缩小筛选范围");
    let sheet = book.add_worksheet();
    sheet.set_name(name)?;
    sheet.set_freeze_panes(1, 0)?;
    if n != 0 {
        sheet.autofilter(0, 0, n as u32, (fields.len() - 1) as u16)?;
    }
    let title = Format::new()
        .set_bold()
        .set_font_color(Color::White)
        .set_background_color(Color::RGB(0x155474));
    for (i, (label, width)) in fields.iter().enumerate() {
        sheet.set_column_width(i as u16, *width)?;
        sheet.write_string_with_format(0, i as u16, *label, &title)?;
    }
    Ok(sheet)
}
const CONTEXT: [(&str, u16); 13] = [
    ("序号", 9),
    ("SITE 名称", 24),
    ("SITE 参考号", 18),
    ("房号", 12),
    ("房间名称", 30),
    ("房间参考号", 18),
    ("房间码", 16),
    ("房间设计库号", 16),
    ("专业", 19),
    ("归属分类", 20),
    ("最小交付单元类型", 20),
    ("最小交付单元名称", 32),
    ("最小交付单元参考号", 23),
];
fn context(s: &mut Worksheet, i: u32, r: &Row, u: &Unit) -> Result<()> {
    s.write_number(i, 0, i)?;
    s.write_string(i, 1, r.site_label())?;
    if let Some(id) = r.site {
        s.write_string(i, 2, id.to_slash_string())?;
    }
    s.write_string(i, 3, &r.room_num)?;
    s.write_string(i, 4, &r.name)?;
    s.write_string(i, 5, r.room.to_slash_string())?;
    s.write_string(i, 6, r.room_code.as_deref().unwrap_or_default())?;
    if let Some(db) = r.dbnum {
        s.write_number(i, 7, db)?;
    }
    s.write_string(i, 8, u.discipline())?;
    s.write_string(i, 9, u.category())?;
    if let Some(id) = u.id {
        s.write_string(i, 10, &u.noun)?;
        s.write_string(i, 11, &u.name)?;
        s.write_string(i, 12, id.to_slash_string())?;
    }
    Ok(())
}
pub(super) fn write(book: &mut Workbook, report: &Report) -> Result<()> {
    anyhow::ensure!(
        !report.rows.is_empty() && report.rows.len() == report.loaded.len(),
        "明细未取齐"
    );
    let mut fields = CONTEXT.to_vec();
    fields.extend([("构件类型", 16), ("构件参考号", 22), ("构件名称", 34)]);
    fields.extend([
        ("自动计算房间", 38),
        ("人工指定房间", 38),
        ("生效房间", 38),
        ("主房间", 30),
        ("归属来源", 20),
        ("复核状态", 20),
    ]);
    let version = report
        .loaded
        .iter()
        .filter_map(|d| d.revision.as_deref())
        .next();
    anyhow::ensure!(
        report
            .loaded
            .iter()
            .all(|d| d.members() == 0 || d.revision.as_deref() == version),
        "归属版本已变化，请重新导出"
    );
    let size = report.loaded.iter().map(Contents::members).sum::<usize>();
    let items = table(book, "构件明细", &fields, size)?;
    let mut i = 0;
    for (r, details) in report.rows.iter().zip(&report.loaded) {
        anyhow::ensure!(
            r.member_count.is_none_or(|n| n == details.members()),
            "清单与明细不一致，请刷新重试"
        );
        for u in &details.units {
            for m in &u.members {
                i += 1;
                context(items, i, r, u)?;
                items.write_string(i, 13, &m.noun)?;
                items.write_string(i, 14, m.id.to_slash_string())?;
                if let Some(a) = details.attribution.get(&m.id) {
                    for (j, val) in [
                        a.automatic.as_str(),
                        a.manual.as_str(),
                        a.effective.as_str(),
                        a.primary.as_str(),
                        if a.manual() {
                            "人工指定"
                        } else {
                            "自动计算"
                        },
                        a.status.as_str(),
                    ]
                    .into_iter()
                    .enumerate()
                    {
                        items.write_string(i, 16 + j as u16, val)?;
                    }
                } else {
                    anyhow::ensure!(details.revision.is_none(), "缺少归属来源，导出已取消");
                    let room = format!("{} ({})", r.room_num, r.room.to_slash_string());
                    items.write_string(i, 16, &room)?;
                    items.write_string(i, 18, &room)?;
                    items.write_string(i, 20, "自动计算")?;
                    items.write_string(i, 21, "未核对人工纠正")?;
                }
                if !m.name.is_empty() {
                    items.write_string(i, 15, &m.name)?;
                }
            }
        }
    }
    let mut fields = CONTEXT.to_vec();
    fields.extend([
        ("该房间内构件数", 19),
        ("人工调整构件数", 20),
        ("待复核或失效构件数", 24),
    ]);
    let count = report
        .loaded
        .iter()
        .flat_map(|d| &d.units)
        .filter(|u| u.id.is_some())
        .count();
    let units = table(book, "最小交付单元", &fields, count)?;
    let mut i = 0;
    for (r, details) in report.rows.iter().zip(&report.loaded) {
        for u in &details.units {
            if u.id.is_some() {
                i += 1;
                context(units, i, r, u)?;
                units.write_number(i, 13, u.members.len() as f64)?;
                let meta = || {
                    u.members
                        .iter()
                        .filter_map(|m| details.attribution.get(&m.id))
                };
                units.write_number(i, 14, meta().filter(|v| v.manual()).count() as f64)?;
                units.write_number(i, 15, meta().filter(|v| v.pending()).count() as f64)?;
            }
        }
    }
    Ok(())
}
