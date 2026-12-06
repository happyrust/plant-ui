use std::str::FromStr;
use std::time::Instant;

use aios_core::{RefU64, RefnoEnum};
use anyhow::Result;
use plant_ui_data::room::ElementRooms;

fn json_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn fnv1a_64(items: &[String]) -> String {
    let mut h: u64 = 0xcbf29ce484222325;
    for s in items {
        for &b in s.as_bytes() {
            h ^= b as u64;
            h = h.wrapping_mul(0x100000001b3);
        }
        h ^= b'\n' as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    format!("{h:016x}")
}

#[tokio::main]
async fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let mut iters: usize = 5;
    let mut i = 1;
    while i < args.len() {
        if args[i] == "--iters" && i + 1 < args.len() {
            iters = args[i + 1].parse().unwrap_or(5);
            i += 2;
        } else {
            i += 1;
        }
    }

    let t_conn0 = Instant::now();
    plant_ui_data::connect().await?;
    let connect_ms = t_conn0.elapsed().as_secs_f64() * 1000.0;

    // P1: sample_named_elements(200)
    let mut p1_lines = Vec::new();
    let mut p1_refnos = Vec::new();
    let t_p1 = Instant::now();
    for iter_idx in 0..iters {
        let rows = plant_ui_data::sample_named_elements(200).await?;
        if iter_idx == 0 {
            for (r, name, noun) in &rows {
                if let Ok(u) = RefU64::from_str(r) {
                    p1_refnos.push(u);
                }
                p1_lines.push(format!("{r}|{name}|{noun}"));
            }
            p1_lines.sort();
        }
    }
    let p1_ms = t_p1.elapsed().as_secs_f64() * 1000.0;

    // P2: nouns_of(&refnos)
    let mut p2_lines = Vec::new();
    let t_p2 = Instant::now();
    for iter_idx in 0..iters {
        let map = plant_ui_data::nouns_of(&p1_refnos).await?;
        if iter_idx == 0 {
            p2_lines = map
                .into_iter()
                .map(|(k, v)| format!("{}|{v}", k.to_string()))
                .collect();
            p2_lines.sort();
        }
    }
    let p2_ms = t_p2.elapsed().as_secs_f64() * 1000.0;

    // P3: search_names_by_prefix("/1", 100)
    let mut p3_lines = Vec::new();
    let t_p3 = Instant::now();
    for iter_idx in 0..(iters * 2) {
        let hits = plant_ui_data::search_names_by_prefix("/1", 100).await?;
        if iter_idx == 0 {
            p3_lines = hits
                .into_iter()
                .map(|h| format!("{}|{}|{}|{}", h.refno, h.name, h.noun, h.dbnum))
                .collect();
            p3_lines.sort();
        }
    }
    let p3_ms = t_p3.elapsed().as_secs_f64() * 1000.0;

    // P4: all_panel_rooms() + element_rooms(24384/102)
    let target_room_el = RefnoEnum::from(
        RefU64::from_str("24384/102").map_err(|e| anyhow::anyhow!("{e:?}"))?,
    );
    let mut p4_lines = Vec::new();
    let t_p4 = Instant::now();
    for iter_idx in 0..iters {
        let panels = plant_ui_data::room::all_panel_rooms().await?;
        let elem_rooms = plant_ui_data::room::element_rooms(target_room_el, None).await?;
        if iter_idx == 0 {
            for (p, r) in panels {
                p4_lines.push(format!("P|{p}|{r}"));
            }
            if let ElementRooms::Edges(edges) = elem_rooms {
                for e in edges {
                    p4_lines.push(format!(
                        "E|{}|{}|{}|{}",
                        e.room_num,
                        e.room_code.unwrap_or_default(),
                        e.panel,
                        e.via_member
                    ));
                }
            }
            p4_lines.sort();
        }
    }
    let p4_ms = t_p4.elapsed().as_secs_f64() * 1000.0;

    // P5: name_index::load_corpus(&[8000])
    let mut p5_lines = Vec::new();
    let t_p5 = Instant::now();
    for iter_idx in 0..iters {
        let corpus = plant_ui_data::name_index::load_corpus(&[8000], |_, _| {}).await?;
        if iter_idx == 0 {
            p5_lines = corpus
                .into_iter()
                .map(|h| format!("{}|{}|{}|{}", h.refno, h.name, h.noun, h.dbnum))
                .collect();
            p5_lines.sort();
        }
    }
    let p5_ms = t_p5.elapsed().as_secs_f64() * 1000.0;

    // P6: query_inst_refnos_by_root_anc(24384/46) + query_insts_flat
    let root_site = RefnoEnum::from(
        RefU64::from_str("24384/46").map_err(|e| anyhow::anyhow!("{e:?}"))?,
    );
    let mut p6_lines = Vec::new();
    let t_p6 = Instant::now();
    for iter_idx in 0..iters {
        let inst_refnos = aios_core::query_inst_refnos_by_root_anc(root_site).await?;
        let (ready, missing) = aios_core::query_insts_flat(&inst_refnos).await?;
        if iter_idx == 0 {
            for r in &inst_refnos {
                p6_lines.push(format!("I|{r}"));
            }
            for q in &ready {
                p6_lines.push(format!("R|{}|{}", q.refno, q.owner));
            }
            for m in &missing {
                p6_lines.push(format!("M|{m}"));
            }
            p6_lines.sort();
        }
    }
    let p6_ms = t_p6.elapsed().as_secs_f64() * 1000.0;

    let payload = format!(
        "BENCH_JSON:{{\"connect_ms\":{:.3},\"P1\":{{\"ms\":{:.3},\"rows\":{},\"fnv\":\"{}\"}},\"P2\":{{\"ms\":{:.3},\"rows\":{},\"fnv\":\"{}\"}},\"P3\":{{\"ms\":{:.3},\"rows\":{},\"fnv\":\"{}\"}},\"P4\":{{\"ms\":{:.3},\"rows\":{},\"fnv\":\"{}\"}},\"P5\":{{\"ms\":{:.3},\"rows\":{},\"fnv\":\"{}\"}},\"P6\":{{\"ms\":{:.3},\"rows\":{},\"fnv\":\"{}\"}},\"digests\":{{\"P1\":{},\"P2\":{},\"P3\":{},\"P4\":{},\"P5\":{},\"P6\":{}}}}}",
        connect_ms,
        p1_ms, p1_lines.len(), fnv1a_64(&p1_lines),
        p2_ms, p2_lines.len(), fnv1a_64(&p2_lines),
        p3_ms, p3_lines.len(), fnv1a_64(&p3_lines),
        p4_ms, p4_lines.len(), fnv1a_64(&p4_lines),
        p5_ms, p5_lines.len(), fnv1a_64(&p5_lines),
        p6_ms, p6_lines.len(), fnv1a_64(&p6_lines),
        json_escape(&p1_lines.join("\n")),
        json_escape(&p2_lines.join("\n")),
        json_escape(&p3_lines.join("\n")),
        json_escape(&p4_lines.join("\n")),
        json_escape(&p5_lines.join("\n")),
        json_escape(&p6_lines.join("\n")),
    );
    println!("{payload}");
    Ok(())
}
