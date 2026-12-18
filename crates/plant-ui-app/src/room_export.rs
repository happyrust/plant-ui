//! 导出点击时的已排序快照，写文件与下载共用一份工作簿。
use anyhow::Result;
use plant_ui::room_browser::Row;
use rust_xlsxwriter::{Color, Format, Workbook};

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

fn workbook(rows: &[Row]) -> Result<Vec<u8>> {
    anyhow::ensure!(!rows.is_empty(), "没有可导出的房间");
    anyhow::ensure!(
        rows.len() < 1_048_576,
        "超过 Excel 单表行数上限，请缩小筛选范围"
    );
    let mut book = Workbook::new();
    let sheet = book.add_worksheet();
    sheet.set_name("房间列表")?;
    sheet.set_freeze_panes(1, 0)?;
    sheet.autofilter(0, 0, rows.len() as u32, 10)?;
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
        sheet.write_string(i, 10, row.status_label())?;
    }
    Ok(book.save_to_buffer()?)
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
    format!("{prefix}_房间列表_{}.xlsx", timestamp())
}

#[derive(Default)]
pub(crate) struct Export {
    #[cfg(not(target_arch = "wasm32"))]
    pending: Option<std::sync::mpsc::Receiver<String>>,
}

impl Export {
    pub fn start(&mut self, project: &str, rows: Vec<Row>, ctx: &egui::Context) -> Option<String> {
        if rows.is_empty() {
            return None;
        }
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
                    .set_title("导出房间列表")
                    .add_filter("Excel 工作簿", &["xlsx"])
                    .set_file_name(&name)
                    .save_file()
                {
                    None => "已取消导出".to_owned(),
                    Some(path) => {
                        match workbook(&rows).and_then(|bytes| Ok(std::fs::write(&path, bytes)?)) {
                            Ok(()) => format!("已导出 {} 间房 · {}", rows.len(), path.display()),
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
                match workbook(&rows).and_then(|bytes| download(&name, &bytes)) {
                    Ok(()) => format!("已请求下载 {} 间房 · {name}", rows.len()),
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
fn download(name: &str, data: &[u8]) -> Result<()> {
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
    options.set_type("application/vnd.openxmlformats-officedocument.spreadsheetml.sheet");
    let blob = Blob::new_with_u8_array_sequence_and_options(&parts, &options)
        .map_err(|_| anyhow::anyhow!("无法创建工作簿"))?;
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
        assert!(filename("a/b").starts_with("a_b_房间列表_"));
    }
}
