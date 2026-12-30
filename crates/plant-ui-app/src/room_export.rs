//! 导出点击时的已排序快照，写文件与下载共用一份工作簿。
use anyhow::Result;
use plant_ui::room_browser::Row;
#[path = "room_sheets.rs"]
mod sheets;
use rust_xlsxwriter::{Color, Format, Workbook};
pub(crate) use sheets::Report;

const HEADERS: [&str; 11] = [
    "序号",
    "SITE 名称",
    "SITE 参考号",
    "设计库号",
    "房间参考号",
    "房号",
    "房间码",
    "房间名称",
    "面板数量",
    "成员数量",
    "房间状态",
];

fn report_book(report: &Report) -> Result<Vec<u8>> {
    let mut book = Workbook::new();
    sheets::write(&mut book, report)?;
    summary(&mut book, &report.rows,Some(&report.loaded))?;
    Ok(book.save_to_buffer()?)
}

#[cfg(test)]
fn workbook(rows: &[Row]) -> Result<Vec<u8>> {
    let mut book = Workbook::new();
    summary(&mut book, rows,None)?;
    Ok(book.save_to_buffer()?)
}

fn summary(book: &mut Workbook, rows: &[Row],loaded:Option<&[plant_ui::room_browser::Contents]>) -> Result<()> {
    anyhow::ensure!(!rows.is_empty(), "没有可导出的房间");
    anyhow::ensure!(
        rows.len() < 1_048_576,
        "超过 Excel 单表行数上限，请缩小筛选范围"
    );
    let sheet = book.add_worksheet();
    sheet.set_name("房间列表")?;
    sheet.set_freeze_panes(1, 0)?;
    sheet.autofilter(0, 0, rows.len() as u32, if loaded.is_some(){15}else{10})?;
    let title = Format::new()
        .set_bold()
        .set_font_color(Color::White)
        .set_background_color(Color::RGB(0x155474));
    for (c, width) in [9, 30, 20, 14, 20, 16, 23, 42, 14, 14, 25]
        .into_iter()
        .enumerate()
    {
        sheet.set_column_width(c as u16, width as f64)?;
        sheet.write_string_with_format(0, c as u16, HEADERS[c], &title)?;
    }
    if loaded.is_some(){
        for (c,label) in ["自动计算成员数","生效成员数","人工移入数","人工移出数","待复核或失效数"].iter().enumerate(){
            let col=11+c as u16;
            sheet.set_column_width(col,22.)?;
            sheet.write_string_with_format(0,col,*label,&title)?;
        }
    }
    for (index, row) in rows.iter().enumerate() {
        let i = index as u32 + 1;
        sheet.write_number(i, 0, i)?;
        sheet.write_string(i, 1, row.site_label())?;
        if let Some(site) = row.site {
            sheet.write_string(i, 2, site.to_slash_string())?;
        }
        if let Some(dbnum) = row.dbnum {
            sheet.write_number(i, 3, dbnum)?;
        }
        sheet.write_string(i, 4, row.room.to_slash_string())?;
        sheet.write_string(i, 5, &row.room_num)?;
        sheet.write_string(i, 6, row.room_code.as_deref().unwrap_or_default())?;
        sheet.write_string(i, 7, &row.name)?;
        sheet.write_number(i, 8, row.panel_count as f64)?;
        if let Some(count) = row.member_count {
            sheet.write_number(i, 9, count as f64)?;
        }
        if let Some(all)=loaded {
            let d=&all[index];let count=d.members();
            let auto=(count+d.moved_out).checked_sub(d.moved_in).ok_or_else(||anyhow::anyhow!("纠正统计与房间成员不匹配"))?;
            for (j,n) in [auto,count,d.moved_in,d.moved_out,d.pending].iter().enumerate(){
                sheet.write_number(i,11+j as u16,*n as f64)?;
            }
        }
        sheet.write_string(i, 10, row.status_label())?;
    }
    Ok(())
}

#[cfg(not(target_arch = "wasm32"))]
fn timestamp() -> String {
    chrono::Local::now().format("%Y%m%d_%H%M%S").to_string()
}

#[cfg(target_arch = "wasm32")]
fn timestamp() -> String {
    let now = js_sys::Date::new_0();
    format!(
        "{:04}{:02}{:02}_{:02}{:02}{:02}",
        now.get_full_year(),
        now.get_month() + 1,
        now.get_date(),
        now.get_hours(),
        now.get_minutes(),
        now.get_seconds()
    )
}

fn filename(project: &str) -> String {
    let project = project
        .trim()
        .replace(|c: char| c.is_control() || r#"/\:*?"<>|"#.contains(c), "_");
    let prefix = if project.is_empty() {
        "项目"
    } else {
        &project
    };
    format!("{prefix}_房间构件明细_{}.xlsx", timestamp())
}

#[derive(Default)]
pub(crate) struct Export {
    #[cfg(not(target_arch = "wasm32"))]
    pending: Option<std::sync::mpsc::Receiver<String>>,
}

impl Export {
    pub fn start(&mut self, project: &str, report: Report, ctx: &egui::Context) -> Option<String> {
        let rows = &report.rows;
        if rows.is_empty() {
            return None;
        }
        let total = rows.len();
        let members = report.loaded.iter().map(|x| x.members()).sum::<usize>();
        let name = filename(project);
        #[cfg(not(target_arch = "wasm32"))]
        {
            if self.pending.is_some() {
                return None;
            }
            let (tx, rx) = std::sync::mpsc::channel();
            self.pending = Some(rx);
            let ctx = ctx.clone();
            std::thread::spawn(move || {
                let result = match rfd::FileDialog::new()
                    .set_title("导出交付单元与构件明细")
                    .add_filter("Excel 工作簿", &["xlsx"])
                    .set_file_name(&name)
                    .save_file()
                {
                    None => "已取消导出".to_owned(),
                    Some(path) => {
                        match report_book(&report)
                            .and_then(|bytes| Ok(std::fs::write(&path, bytes)?))
                        {
                            Ok(()) => format!(
                                "已导出 {total} 间房、{members} 个构件归属 · {}",
                                path.display()
                            ),
                            Err(e) => format!("导出失败，请重试 · {e}"),
                        }
                    }
                };
                let _ = tx.send(result);
                ctx.request_repaint();
            });
            None
        }
        #[cfg(target_arch = "wasm32")]
        {
            let _ = ctx;
            Some(
                match report_book(&report).and_then(|bytes| download(&name, &bytes,"application/vnd.openxmlformats-officedocument.spreadsheetml.sheet")) {
                    Ok(()) => format!("已请求下载 {total} 间房、{members} 个构件归属 · {name}"),
                    Err(e) => format!("导出失败，请重试 · {e}"),
                },
            )
        }
    }
    pub fn poll(&mut self) -> Option<String> {
        #[cfg(not(target_arch = "wasm32"))]
        {
            use std::sync::mpsc::TryRecvError;
            let message = match self.pending.as_ref()?.try_recv() {
                Ok(message) => message,
                Err(TryRecvError::Empty) => return None,
                Err(TryRecvError::Disconnected) => "导出中断，请重试".to_owned(),
            };
            self.pending = None;
            Some(message)
        }
        #[cfg(target_arch = "wasm32")]
        None
    }
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn download(name: &str, data: &[u8],mime:&str) -> Result<()> {
    use wasm_bindgen::JsCast;
    use web_sys::{Blob, BlobPropertyBag, HtmlAnchorElement, Url};
    let window = web_sys::window().ok_or_else(|| anyhow::anyhow!("浏览器窗口不可用"))?;
    let doc = window
        .document()
        .ok_or_else(|| anyhow::anyhow!("网页不可用"))?;
    let body = doc.body().ok_or_else(|| anyhow::anyhow!("页面未就绪"))?;
    let link = doc
        .create_element("a")
        .ok()
        .and_then(|e| e.dyn_into::<HtmlAnchorElement>().ok())
        .ok_or_else(|| anyhow::anyhow!("无法创建下载链接"))?;
    let parts = js_sys::Array::new();
    parts.push(&js_sys::Uint8Array::from(data));
    let options = BlobPropertyBag::new();
    options.set_type(mime);
    let blob = Blob::new_with_u8_array_sequence_and_options(&parts, &options)
        .map_err(|_| anyhow::anyhow!("无法创建下载文件"))?;
    let url =
        Url::create_object_url_with_blob(&blob).map_err(|_| anyhow::anyhow!("无法获取下载地址"))?;
    link.set_href(&url);
    link.set_download(name);
    let result = body.append_child(&link);
    if result.is_ok() {
        link.click();
        link.remove();
    }
    // 给浏览器处理下载导航的机会，随后归还 Blob 占用的内存。
    let revoke = url.clone();
    let callback = wasm_bindgen::closure::Closure::once_into_js(move || {
        let _ = Url::revoke_object_url(&revoke);
    });
    if window
        .set_timeout_with_callback_and_timeout_and_arguments_0(callback.unchecked_ref(), 1000)
        .is_err()
    {
        let _ = Url::revoke_object_url(&url);
    }
    result.map_err(|_| anyhow::anyhow!("无法启动下载"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use calamine::{Data, Reader, Xlsx};
    use plant_ui::RefU64;
    #[test]
    fn detail_book_keeps_cross_room_members_and_unassigned_rows() {
        use plant_ui::room_browser::{Contents, Member, Unit};
        let id = |v| RefU64::from_two_nums(22001, v);
        let make = |v| Row {
            room: id(v),
            site: Some(id(1)),
            site_name: "/SITE".into(),
            dbnum: Some(3),
            room_num: "R971".into(),
            name: "/S-RM-R971".into(),
            room_code: None,
            panel_count: 1,
            member_count: Some(1),
            valid_name: true,
            pending_recalc: false,
        };
        let contents = |unit| Contents {
            attribution:Default::default(),moved_in:0,moved_out:0,pending:0,revision:None,
            units: vec![Unit {
                id: unit,
                noun: if unit.is_some() { "BRAN" } else { "VALV" }.to_owned(),
                spec: Some(1),
                name: "=TEST()".into(),
                members: vec![Member {
                    id: id(88),
                    noun: "VALV".into(),
                    name: "=X".into(),
                }],
            }],
        };
        let report = Report {
            rows: vec![make(10), make(20)],
            loaded: vec![contents(Some(id(99))), contents(None)],
        };
        let bytes = report_book(&report).unwrap();
        let mut x = Xlsx::new(std::io::Cursor::new(bytes)).unwrap();
        assert_eq!(x.sheet_names(), &["构件明细", "最小交付单元", "房间列表"]);
        let values = x.worksheet_range("构件明细").unwrap();
        assert_eq!(values.get_size(), (3, 22));
        assert_eq!(values[(1, 5)], Data::String("22001/10".into()));
        assert_eq!(values[(2, 5)], Data::String("22001/20".into()));
        assert_eq!(values[(1, 14)], values[(2, 14)]);
        assert_eq!(values[(1, 9)], Data::String("最小交付单元".into()));
        assert_eq!(values[(2, 9)], Data::String("非最小交付单元".into()));
        assert_eq!(values[(2, 12)], Data::Empty);
        assert_eq!(x.worksheet_range("最小交付单元").unwrap().height(), 2);
        assert!(
            x.worksheet_formula("构件明细")
                .unwrap()
                .used_cells()
                .next()
                .is_none()
        );
    }
    #[test]
    #[ignore = "本机真实房间树采集目录"]
    fn captured_rooms_detail_book() {
        let path = std::path::PathBuf::from(std::env::var_os("ROOM_TREE_CAPTURE").unwrap());
        let load = |p: &str| std::fs::read(path.join(p)).unwrap();
        let mut ov: crate::room_catalog::Overview =
            serde_json::from_slice(&load("overview.json")).unwrap();
        let cr: plant_ui::room_tree::RoomsResponse =
            serde_json::from_slice(&load("counts.json")).unwrap();
        ov.registry.rooms = cr.rooms;
        let listing = crate::room_catalog::overview(ov).unwrap();
        let mut vm = plant_ui::room_browser::Vm::Idle;
        crate::room_catalog::Requests::default().publish(&mut vm, listing);
        let plant_ui::room_browser::Vm::Ready(list) = vm else {
            panic!()
        };
        let mut loaded = Vec::new();
        for r in &list.rows {
            if r.panel_count == 0 {
                loaded.push(Default::default());
                continue;
            }
            let raw = load(&format!("trees/{}-1.json", r.room));
            let meta: serde_json::Value = serde_json::from_slice(&raw).unwrap();
            let mut tree: plant_ui::room_tree::TreeResponse = serde_json::from_slice(&raw).unwrap();
            for n in 2..=meta["leaf_pages"].as_u64().unwrap_or(1) {
                let part =
                    serde_json::from_slice(&load(&format!("trees/{}-{n}.json", r.room))).unwrap();
                tree = plant_ui::room_tree::merge_tree_leaves(&tree, &part);
            }
            loaded.push(crate::room_contents::from_tree(r, &tree).unwrap());
        }
        let bytes = report_book(&Report {
            rows: list.rows,
            loaded,
        })
        .unwrap();
        std::fs::write(path.join("native-detail.xlsx"), bytes).unwrap();
    }
    #[test]
    fn exported_cells_preserve_order_types_and_untrusted_labels() {
        let mut row = Row {
            room: RefU64::from_two_nums(24381, 20),
            site: Some(RefU64::from_two_nums(24381, 2)),
            site_name: "中文区域".into(),
            dbnum: Some(7997),
            room_num: "0001".into(),
            name: "=1+2".into(),
            room_code: Some("000003".into()),
            panel_count: 2,
            member_count: None,
            valid_name: true,
            pending_recalc: false,
        };
        let first = row.clone();
        let mut many = vec![first.clone(); 10000];
        for (i, r) in many.iter_mut().enumerate() {
            r.room = RefU64::from_two_nums(24381, (i + 1) as u32);
        }
        let bytes = workbook(&many).unwrap();
        let mut large = Xlsx::new(std::io::Cursor::new(bytes)).unwrap();
        let table = large.worksheet_range("房间列表").unwrap();
        assert_eq!(table.get_size(), (10001, 11));
        assert_eq!(table[(10000, 4)], Data::String("24381/10000".into()));
        row.room = RefU64::from_two_nums(24381, 11);
        row.member_count = Some(0);
        row.site = None;
        row.site_name.clear();
        let bytes = workbook(&[first, row]).unwrap();
        let mut book = Xlsx::new(std::io::Cursor::new(bytes)).unwrap();
        let range = book.worksheet_range("房间列表").unwrap();
        assert_eq!(range.get_size(), (3, 11));
        assert_eq!(range[(1, 1)], Data::String("中文区域".into()));
        assert_eq!(range[(1, 4)], Data::String("24381/20".into()));
        assert_eq!(range[(1, 5)], Data::String("0001".into()));
        assert_eq!(range[(1, 6)], Data::String("000003".into()));
        assert_eq!(range[(1, 7)], Data::String("=1+2".into()));
        assert_eq!(range[(1, 9)], Data::Empty);
        assert!(matches!(range[(2, 9)], Data::Float(0.) | Data::Int(0)));
        assert_eq!(range[(2, 1)], Data::String("未知 SITE".into()));
        assert!(
            book.worksheet_formula("房间列表")
                .unwrap()
                .used_cells()
                .next()
                .is_none()
        );
        assert!(workbook(&[]).is_err());
        assert!(filename("a/b").starts_with("a_b_房间构件明细_"));
    }
}
