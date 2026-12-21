//! 渲染统计：三维视口右上角那块读数——显卡、帧率、三角形与网格实例的数量。
//!
//! 数都是宿主量的（`plant_ui_view3d` 的 `stats` 模块每半秒结一次账），这里只定它交过来的形状，并把数换成
//! 面板上的字；画在 `workbench::view3d`。开关是 HUD 上的「统计」，记在设置里
//! （[`crate::settings::Settings::viewport_stats`]）；收着的时候宿主不量，[`crate::vm::View3dVm::stats`] 是 `None`。
//!
//! 几个口径，面板上的悬停说明与 `CONTEXT.md`「渲染统计」说的是同一件事：
//!
//! - **画出**：这一刻真交给显卡画的模型网格实例——没被隐藏、在相机视野里、网格文件已经到了。被别的构件挡住的
//!   照样算：没有做遮挡剔除，显卡确实画了它。三维停画时停在最后画的那一帧上。
//! - **场景**：场景里全部的模型网格实例，藏着的、视野外的、网格还没到或没取到的都算；三角形只数网格已经到了的。
//! - 只数模型：地面网格、三轴、尺寸标注、线框图层、房间视图里画的房间体、断口与孔洞切削体这些辅助几何都不算。
//!   房间与它的面板（ROOM / PANE）当普通模型显示出来时照常算；画不出实体的直段（虚线）算一个实例、0 个三角形。
//! - 三角形按实例各算一遍：同一份网格摆一百处就是一百份，显卡也是这么画的。一帧里它们还要各过几遍通道
//!   （法线预通道、主通道、选中遮罩），这里不乘。

/// 显卡是哪一类（wgpu 适配器报的设备类型）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum GpuKind {
    Discrete,
    Integrated,
    Virtual,
    /// CPU 上的软件渲染（WARP、lavapipe 这一类）。
    Software,
    /// 适配器没说，或者说的是「其它」。浏览器里多半是这一项。
    #[default]
    Unknown,
}

impl GpuKind {
    /// 面板上的叫法；不知道就不说。
    pub const fn label(self) -> Option<&'static str> {
        match self {
            Self::Discrete => Some("独立显卡"),
            Self::Integrated => Some("集成显卡"),
            Self::Virtual => Some("虚拟显卡"),
            Self::Software => Some("软件渲染"),
            Self::Unknown => None,
        }
    }
}

/// 渲染器跑在哪块卡、哪条后端上。进程内不变，启动时问一次。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct GpuInfo {
    /// 适配器名（显卡型号）。浏览器藏着型号时可能是空串或一个笼统的名字。
    pub name: String,
    /// 图形后端的名字：Vulkan / DX12 / Metal / OpenGL / WebGL2 / WebGPU。
    pub backend: String,
    pub kind: GpuKind,
    /// 驱动名与版本，适配器报什么就是什么；可能是空串。
    pub driver: String,
    pub driver_info: String,
}

impl GpuInfo {
    /// 驱动那两格拼成一句；两格都空就是 `None`。
    pub fn driver_text(&self) -> Option<String> {
        let text = [self.driver.trim(), self.driver_info.trim()]
            .into_iter()
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
        (!text.is_empty()).then_some(text)
    }
}

/// 一个统计窗口（半秒上下）里的帧。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FrameStats {
    /// 界面主循环每秒跑了几帧。
    pub fps: f32,
    /// 平均一帧多久（毫秒）。
    pub frame_ms: f32,
    /// 这一窗里最长的一帧（毫秒）。平均数好看、这一格很大，就是有卡顿。
    pub longest_ms: f32,
    pub p95_ms: f32,
    /// 这一窗里三维离屏相机真画了的帧，折成每秒。`0` = 三维这一窗里一直闲着（场景没变，不重画）。
    pub viewport_fps: f32,
}

/// 场景里的模型网格实例与三角形；口径见模块头。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SceneStats {
    /// 场景里的模型网格实例（含藏着的、视野外的、网格还没到的）。
    pub instances: u64,
    /// 其中画出的。
    pub instances_drawn: u64,
    /// 场景里网格已到的实例的三角形总数。
    pub triangles: u64,
    /// 其中画出的。
    pub triangles_drawn: u64,
    /// 这些实例一共用了多少份不同的网格（已到的）。实例数比它大得多，说明网格复用得多。
    pub meshes: u64,
}

/// CPU-side inventory for loaded model assets. Native draw counts are only
/// reported when an instrumented renderer supplies them.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BatchStats {
    pub source_vertices: u64,
    pub vertices: u64,
    pub indices: u64,
    pub materials: u64,
    pub groups: u64,
    pub singletons: u64,
    pub duplicate_meshes: u64,
    pub duplicate_materials: u64,
    pub main_draws: Option<u32>,
    pub gpu_ms: Option<f32>,
}

/// 宿主交给绘制层的一份渲染统计。刚打开、还没量满一个窗口时只有显卡与渲染目标两样有数，其余是 `None`。
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ViewportStats {
    /// 没有渲染设备（单元测试）时为 `None`。
    pub gpu: Option<GpuInfo>,
    /// 渲染器的显存分配器此刻分给本程序的字节数。后端不报（WebGL2 / OpenGL）就是 `None`。
    pub gpu_memory_bytes: Option<u64>,
    pub frames: Option<FrameStats>,
    pub scene: Option<SceneStats>,
    /// 三维离屏图的物理像素尺寸（已含超采样倍数）。
    pub target: [u32; 2],
    /// 超采样倍数：离屏图每条边是视口的几倍。1 = 不超采样。
    pub target_scale: u32,
    pub batches: Option<BatchStats>,
}

/// 面板上的一行：左边的名字、右边的读数，悬停说清这一行数的是什么。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatRow {
    pub label: &'static str,
    pub value: String,
    pub hint: String,
}

/// 还没有数时的占位。
const PENDING: &str = "—";

impl ViewportStats {
    /// 面板从上到下的各行。拿不到的整行不出（显卡、显存），还没量到的写「—」（帧率、三角形、实例）：
    /// 前一种这台机器上永远没有，空着一行只会让人等；后一种半秒之内就有。
    pub fn rows(&self) -> Vec<StatRow> {
        let mut rows = Vec::with_capacity(8);
        if let Some(gpu) = &self.gpu {
            let name = if gpu.name.trim().is_empty() {
                "未报型号".to_owned()
            } else {
                gpu.name.trim().to_owned()
            };
            let mut detail = format!("{name}\n后端 {}", gpu.backend);
            if let Some(kind) = gpu.kind.label() {
                detail.push_str(&format!(" · {kind}"));
            }
            match gpu.driver_text() {
                Some(driver) => detail.push_str(&format!("\n驱动 {driver}")),
                None => detail.push_str("\n驱动版本适配器没报"),
            }
            rows.push(StatRow {
                label: "显卡",
                value: name,
                hint: detail.clone(),
            });
            rows.push(StatRow {
                label: "后端",
                value: match gpu.kind.label() {
                    Some(kind) => format!("{} · {kind}", gpu.backend),
                    None => gpu.backend.clone(),
                },
                hint: detail,
            });
        }
        if let Some(b)=&self.batches {
            rows.push(StatRow {
                label:"几何",
                value:format!("顶点 {} → {} · 索引 {}", b.source_vertices,b.vertices,b.indices),
                hint:format!("{} 种材质，{} 个网格与材质组合，其中 {} 个单实例。组合数为 CPU 估计。",b.materials,b.groups,b.singletons),
            });
            rows.push(StatRow{
                label:"绘制",
                value:format!("P95 {} · 主绘制 {} · GPU {}",
                    self.frames.map_or_else(||"—".to_owned(),|x|format!("{:.1} ms",x.p95_ms)),
                    b.main_draws.map_or_else(||"—".to_owned(),|x|x.to_string()),
                    b.gpu_ms.map_or_else(||"—".to_owned(),|x|format!("{x:.2} ms"))),
                hint:"主绘制统计不透明阶段的实际提交次数。未启用采样或设备不支持时显示 —。".to_owned(),
            });
        }
        if let Some(bytes) = self.gpu_memory_bytes {
            rows.push(StatRow {
                label: "显存",
                value: format!("{}（本程序）", memory_text(bytes)),
                hint:
                    "渲染器的显存分配器此刻分给本程序的缓冲与纹理，不含驱动自己的开销和别的程序。\n\
                       显卡一共有多少显存渲染器不报，这里不显示。"
                        .to_owned(),
            });
        }
        rows.push(StatRow {
            label: "帧率",
            value: match self.frames {
                Some(frames) => format!(
                    "{:.1} fps · {:.1} ms · 最长 {:.1} ms",
                    frames.fps, frames.frame_ms, frames.longest_ms
                ),
                None => PENDING.to_owned(),
            },
            hint: "界面主循环每秒跑几帧、平均一帧多久、这半秒里最长的一帧。\n\
                   三维不动时界面照常按这个帧率走，只是不重画三维（见下一行）。"
                .to_owned(),
        });
        rows.push(StatRow {
            label: "三维",
            value: match self.frames {
                Some(frames) => viewport_redraw_text(frames.viewport_fps),
                None => PENDING.to_owned(),
            },
            hint: "三维画面只在场景有变化时重画：相机在动、模型在装、选中或显隐变了。\n\
                   闲着时显卡不画三维，帧率高不代表模型轻——转动视角时再看帧率。"
                .to_owned(),
        });
        rows.push(StatRow {
            label: "三角形",
            value: match self.scene {
                Some(scene) => drawn_of_scene(scene.triangles_drawn, scene.triangles),
                None => PENDING.to_owned(),
            },
            hint: "画出：没被隐藏、在视野里、网格已到的实例的三角形之和（被挡住的也算，显卡照样画了）。\n\
                   场景：场景里全部实例的三角形之和，藏着的、视野外的都算。\n\
                   同一份网格摆几处就算几份；只数模型，地面网格、三轴、标注这些不算。"
                .to_owned(),
        });
        rows.push(StatRow {
            label: "网格实例",
            value: match self.scene {
                Some(scene) => format!(
                    "{} · {} 种网格",
                    drawn_of_scene(scene.instances_drawn, scene.instances),
                    grouped(scene.meshes)
                ),
                None => PENDING.to_owned(),
            },
            hint: "一个网格实例 = 场景里摆着的一份网格（一个元素可以有几个）。\n\
                   画出 / 场景的口径同上一行；场景这一格连网格还没到或没取到的也算。\n\
                   几种网格：这些实例一共用了多少份不同的网格。"
                .to_owned(),
        });
        rows.push(StatRow {
            label: "渲染目标",
            value: target_text(self.target, self.target_scale),
            hint: "三维离屏图的像素尺寸。「超采样」开着时按视口的 2×2 倍画再缩回去，\n\
                   拖动视角的那一阵临时降回 1 倍。"
                .to_owned(),
        });
        rows
    }
}

/// 「三维」那一行：这一窗里三维重画了没有、每秒几帧。不到 0.05 帧每秒按没画算——那只可能是浮点残余。
fn viewport_redraw_text(viewport_fps: f32) -> String {
    if viewport_fps < 0.05 {
        "空闲（场景没变，不重画）".to_owned()
    } else {
        format!("重画 {viewport_fps:.1} 帧/秒")
    }
}

fn drawn_of_scene(drawn: u64, scene: u64) -> String {
    format!("画出 {} / 场景 {}", grouped(drawn), grouped(scene))
}

/// 渲染目标的尺寸；超采样时补上倍数，与设置窗「2×2 超采样」同一个写法。
fn target_text([width, height]: [u32; 2], scale: u32) -> String {
    if scale > 1 {
        format!("{width}×{height}（{scale}×{scale} 超采样）")
    } else {
        format!("{width}×{height}")
    }
}

/// 整数按三位一组写：八七位的三角形数不分组就得一位一位地数。
pub fn grouped(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, digit) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

/// 显存用量：不到 1 GB 写整 MB，再大写两位小数的 GB（1 MB = 1024² 字节，与任务管理器同一个算法）。
pub fn memory_text(bytes: u64) -> String {
    const MB: f64 = 1024.0 * 1024.0;
    const GB: f64 = MB * 1024.0;
    let bytes = bytes as f64;
    if bytes >= GB {
        format!("{:.2} GB", bytes / GB)
    } else {
        format!("{:.0} MB", bytes / MB)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn value<'a>(rows: &'a [StatRow], label: &str) -> Option<&'a str> {
        rows.iter()
            .find(|row| row.label == label)
            .map(|row| row.value.as_str())
    }

    fn full() -> ViewportStats {
        ViewportStats {
            gpu: Some(GpuInfo {
                name: "AMD Radeon RX 590 Series".into(),
                backend: "Vulkan".into(),
                kind: GpuKind::Discrete,
                driver: "AMD proprietary driver".into(),
                driver_info: "24.9.1".into(),
            }),
            gpu_memory_bytes: Some(812 * 1024 * 1024),
            frames: Some(FrameStats {
                fps: 59.84,
                frame_ms: 16.71,
                longest_ms: 21.26,
                p95_ms: 21.26,
                viewport_fps: 59.84,
            }),
            scene: Some(SceneStats {
                instances: 24_381,
                instances_drawn: 5_012,
                triangles: 8_765_432,
                triangles_drawn: 1_234_567,
                meshes: 1_024,
            }),
            target: [2448, 1532],
            target_scale: 2,
            batches: None,
        }
    }

    /// 一份齐全的统计逐行写出来：行序、口径词（画出 / 场景）与分组都钉死——面板上能读到的就是这几句。
    #[test]
    fn a_full_reading_is_spelled_out_row_by_row() {
        let rows = full().rows();
        assert_eq!(
            rows.iter().map(|row| row.label).collect::<Vec<_>>(),
            [
                "显卡",
                "后端",
                "显存",
                "帧率",
                "三维",
                "三角形",
                "网格实例",
                "渲染目标"
            ]
        );
        assert_eq!(value(&rows, "显卡"), Some("AMD Radeon RX 590 Series"));
        assert_eq!(value(&rows, "后端"), Some("Vulkan · 独立显卡"));
        assert_eq!(value(&rows, "显存"), Some("812 MB（本程序）"));
        assert_eq!(
            value(&rows, "帧率"),
            Some("59.8 fps · 16.7 ms · 最长 21.3 ms")
        );
        assert_eq!(value(&rows, "三维"), Some("重画 59.8 帧/秒"));
        assert_eq!(
            value(&rows, "三角形"),
            Some("画出 1,234,567 / 场景 8,765,432")
        );
        assert_eq!(
            value(&rows, "网格实例"),
            Some("画出 5,012 / 场景 24,381 · 1,024 种网格")
        );
        assert_eq!(value(&rows, "渲染目标"), Some("2448×1532（2×2 超采样）"));
        // 驱动版本不占一行，收在显卡与后端两行的悬停里。
        let gpu_hint = &rows[0].hint;
        assert!(
            gpu_hint.contains("驱动 AMD proprietary driver 24.9.1"),
            "{gpu_hint}"
        );
        assert_eq!(rows[0].hint, rows[1].hint);
    }

    /// 刚打开的那半秒：帧率与场景还没量到，写「—」，不写 0——「0 个三角形」是一句能当真的话。
    /// 显卡与显存是另一回事：拿不到就是这台机器上没有，整行不出。
    #[test]
    fn readings_not_taken_yet_show_a_dash_and_missing_ones_drop_their_row() {
        let rows = ViewportStats {
            target: [1200, 700],
            target_scale: 1,
            batches: None,
            ..Default::default()
        }
        .rows();
        assert_eq!(
            rows.iter().map(|row| row.label).collect::<Vec<_>>(),
            ["帧率", "三维", "三角形", "网格实例", "渲染目标"]
        );
        for label in ["帧率", "三维", "三角形", "网格实例"] {
            assert_eq!(value(&rows, label), Some("—"), "{label}");
        }
        assert_eq!(
            value(&rows, "渲染目标"),
            Some("1200×700"),
            "不超采样就不提倍数"
        );
    }

    /// 三维闲着要说出来：场景不动时界面照样 60 帧，只看帧率那一行会把一个很重的模型当成很轻。
    #[test]
    fn an_idle_viewport_says_so_instead_of_reporting_zero_frames() {
        let mut stats = full();
        stats.frames.as_mut().unwrap().viewport_fps = 0.0;
        assert_eq!(
            value(&stats.rows(), "三维"),
            Some("空闲（场景没变，不重画）")
        );
        // 一窗里只画了几帧（点了一下选中）：照实报，不归到空闲。
        stats.frames.as_mut().unwrap().viewport_fps = 7.96;
        assert_eq!(value(&stats.rows(), "三维"), Some("重画 8.0 帧/秒"));
    }

    /// 浏览器里的样子：适配器不报类型与驱动，显存没有；型号也可能是空的。不留空格，也不编一个类型出来。
    #[test]
    fn a_browser_adapter_without_kind_or_driver_still_reads_cleanly() {
        let rows = ViewportStats {
            gpu: Some(GpuInfo {
                name: "  ".into(),
                backend: "WebGL2".into(),
                ..Default::default()
            }),
            gpu_memory_bytes: None,
            ..full()
        }
        .rows();
        assert_eq!(value(&rows, "显卡"), Some("未报型号"));
        assert_eq!(value(&rows, "后端"), Some("WebGL2"));
        assert_eq!(value(&rows, "显存"), None);
        assert!(
            rows[0].hint.contains("驱动版本适配器没报"),
            "{}",
            rows[0].hint
        );
    }

    #[test]
    fn integers_are_grouped_by_thousands() {
        for (n, text) in [
            (0, "0"),
            (7, "7"),
            (999, "999"),
            (1_000, "1,000"),
            (12_345, "12,345"),
            (123_456, "123,456"),
            (1_234_567, "1,234,567"),
            (u64::MAX, "18,446,744,073,709,551,615"),
        ] {
            assert_eq!(grouped(n), text);
        }
    }

    #[test]
    fn memory_reads_in_megabytes_then_gigabytes() {
        const MB: u64 = 1024 * 1024;
        assert_eq!(memory_text(0), "0 MB");
        assert_eq!(memory_text(300 * MB + MB / 4), "300 MB");
        assert_eq!(memory_text(300 * MB + 3 * MB / 4), "301 MB");
        assert_eq!(memory_text(1023 * MB), "1023 MB");
        assert_eq!(memory_text(1024 * MB), "1.00 GB");
        assert_eq!(memory_text(3 * 1024 * MB + 256 * MB), "3.25 GB");
    }

    #[test]
    fn the_driver_line_joins_what_the_adapter_gave() {
        let gpu = |driver: &str, info: &str| GpuInfo {
            driver: driver.into(),
            driver_info: info.into(),
            ..Default::default()
        };
        assert_eq!(
            gpu("NVIDIA", "560.94").driver_text().as_deref(),
            Some("NVIDIA 560.94")
        );
        assert_eq!(
            gpu("", " 32.0.15.6094 ").driver_text().as_deref(),
            Some("32.0.15.6094")
        );
        assert_eq!(gpu(" ", "").driver_text(), None);
    }
}
