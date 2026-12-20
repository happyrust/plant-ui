//! 运行中应用的验收探针：走 egui_inspection 线协议（M0-5 起监听的 5719 端口），
//! 读控件树、注入输入、截图。
//!
//! 比 PrintWindow + SetCursorPos 那条路好在三点：不抢窗口焦点（不会误触到别的程序）、
//! 坐标就是 egui 逻辑点（不必按系统 DPI 缩放换算）、注入的事件保证被一帧消化完
//! 才返回，随后的 tree / shot 一定看得到结果。
//!
//! 应用需带 `EGUI_INSPECTION=1` 启动。用法：
//!   inspect tree [关键字]         列控件：角色 / 文本 / 逻辑坐标包围盒，给了关键字就只列匹配的
//!   inspect click <x> <y> [键]    在逻辑坐标点一下；键为 left（默认）或 right，
//!                                 可带 ctrl+ / shift+ 前缀点出多选
//!   inspect drag <x0> <y0> <x1> <y1> [键]  按住指定键拖拽；键为 left（默认）或 right
//!   inspect copy                  发一次复制事件，选中的文本进系统剪贴板
//!   inspect scroll <x> <y> <dy>   在逻辑坐标滚一下（dy 正值内容下移）
//!   inspect type <文本>           往当前焦点控件敲一段文本
//!   inspect key <键>              敲一个键：enter / esc / tab / up / down / backspace / home
//!                                 / a / f / h / s / v / k，可带 ctrl+ 或 shift+ 前缀
//!   inspect shot <文件>           截图存 PNG

use std::net::TcpStream;

use egui::{Key, Modifiers, MouseWheelUnit, PointerButton, Pos2, TouchPhase, pos2, vec2};
use egui_inspection::protocol::{Request, Response, read_handshake, read_message, write_message};

const DEFAULT_ADDR: &str = "127.0.0.1:5719";

/// 探针连哪个地址，读的是应用那一侧同一个 `EGUI_INSPECTION`（`egui_inspection`
/// 的 `bind_addr_from_env` 也认这一格）。
///
/// 有它才能在开着两个实例时点名连自己那一个——默认端口只有先起来的那个占得到，
/// 另一个连探针都挂不上。
fn addr() -> String {
    match std::env::var("EGUI_INSPECTION").as_deref().map(str::trim) {
        Ok("1") | Ok("") | Err(_) => DEFAULT_ADDR.to_owned(),
        Ok(value) if value.eq_ignore_ascii_case("true") => DEFAULT_ADDR.to_owned(),
        Ok(value) => value.to_owned(),
    }
}

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let cmd = args.first().map(String::as_str).unwrap_or("tree");
    match cmd {
        "tree" => tree(args.get(1).map(String::as_str)),
        "click" => {
            let pos = pos2(num(&args, 1)?, num(&args, 2)?);
            let (button, modifiers) = parse_button(args.get(3).map(String::as_str))?;
            apply(vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button,
                    pressed: true,
                    modifiers,
                },
                egui::Event::PointerButton {
                    pos,
                    button,
                    pressed: false,
                    modifiers,
                },
            ])
        }
        "drag" => {
            let (button, modifiers) = parse_button(args.get(5).map(String::as_str))?;
            drag(
                pos2(num(&args, 1)?, num(&args, 2)?),
                pos2(num(&args, 3)?, num(&args, 4)?),
                button,
                modifiers,
            )
        }
        "copy" => apply(vec![egui::Event::Copy]),
        "scroll" => {
            let (x, y, dy) = (num(&args, 1)?, num(&args, 2)?, num(&args, 3)?);
            apply(vec![
                egui::Event::PointerMoved(pos2(x, y)),
                egui::Event::MouseWheel {
                    unit: MouseWheelUnit::Point,
                    delta: vec2(0.0, dy),
                    phase: TouchPhase::Move,
                    modifiers: Modifiers::NONE,
                    source: egui::MouseWheelSource::Unknown,
                },
            ])
        }
        "type" => apply(vec![egui::Event::Text(
            args.get(1).cloned().unwrap_or_default(),
        )]),
        "key" => {
            let (key, modifiers) = parse_key(args.get(1).map(String::as_str).unwrap_or(""))?;
            apply(vec![
                egui::Event::Key {
                    key,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers,
                },
                egui::Event::Key {
                    key,
                    physical_key: None,
                    pressed: false,
                    repeat: false,
                    modifiers,
                },
            ])
        }
        "shot" => shot(args.get(1).map(String::as_str).unwrap_or("shot.png")),
        other => {
            anyhow::bail!(
                "未知命令 {other}；可用：tree / click / drag / copy / scroll / type / key / shot"
            )
        }
    }
}

fn num(args: &[String], i: usize) -> anyhow::Result<f32> {
    args.get(i)
        .ok_or_else(|| anyhow::anyhow!("缺第 {i} 个参数"))?
        .parse()
        .map_err(Into::into)
}

/// Windows 上 egui-winit 会把 Ctrl 同时映射成 `command`，而 `Modifiers::CTRL`
/// 这个常量只置 `ctrl`。探针得照真实按键的样子发，否则读 `modifiers.command` 的
/// 代码（模型树的 Ctrl 多选就是）永远收不到注入的这一下。
const CTRL: Modifiers = Modifiers {
    alt: false,
    ctrl: true,
    shift: false,
    mac_cmd: false,
    command: true,
};

/// `ctrl+` / `shift+` 前缀，`click` 与 `key` 共用一套写法。
fn split_modifiers(name: &str) -> (Modifiers, &str) {
    if let Some(rest) = name.strip_prefix("ctrl+") {
        (CTRL, rest)
    } else if let Some(rest) = name.strip_prefix("shift+") {
        (Modifiers::SHIFT, rest)
    } else {
        (Modifiers::NONE, name)
    }
}

/// 右键菜单要靠副键点出来，多选要靠修饰键，所以点击得说清楚按的是哪个键、带什么修饰。
fn parse_button(name: Option<&str>) -> anyhow::Result<(PointerButton, Modifiers)> {
    let (mods, bare) = split_modifiers(name.unwrap_or("left"));
    let button = match bare {
        "left" => PointerButton::Primary,
        "right" => PointerButton::Secondary,
        other => anyhow::bail!("不认识的鼠标键 {other}；可用：left / right，可带 ctrl+ / shift+"),
    };
    Ok((button, mods))
}

/// 只认验收用得上的这几个键，不做通用键盘映射。
fn parse_key(name: &str) -> anyhow::Result<(Key, Modifiers)> {
    let (mods, bare) = split_modifiers(name);
    let key = match bare {
        "enter" => Key::Enter,
        "esc" => Key::Escape,
        "tab" => Key::Tab,
        "up" => Key::ArrowUp,
        "down" => Key::ArrowDown,
        "backspace" => Key::Backspace,
        "home" => Key::Home,
        "a" => Key::A,
        // 视口工具栏的键位。
        "f" => Key::F,
        "v" => Key::V,
        "k" => Key::K,
        "h" => Key::H,
        "s" => Key::S,
        other => anyhow::bail!("不认识的键 {other}"),
    };
    Ok((key, mods))
}

/// 每条命令开一条新连接：协议是一请求一应答，没有跨命令的会话状态。
fn request(req: &Request) -> anyhow::Result<Response> {
    let addr = addr();
    let stream = TcpStream::connect(&addr).map_err(|e| {
        anyhow::anyhow!("连不上 {addr}（应用是否带 EGUI_INSPECTION=1 启动？）：{e}")
    })?;
    read_handshake(&stream)?;
    write_message(&stream, req)?;
    let resp: Response = read_message(&stream)?;
    if let Response::Error { message } = &resp {
        anyhow::bail!("应用返回错误：{message}");
    }
    Ok(resp)
}

fn apply(events: Vec<egui::Event>) -> anyhow::Result<()> {
    request(&Request::ApplyEvents { events })?;
    println!("ok");
    Ok(())
}

/// 按住指定键从 `from` 拖到 `to`。拆成三次请求发：拖动在 egui 里是跨帧状态机，
/// 按下 / 移动 / 松开挤进同一帧只会被当成一次点击，选不出文本。
fn drag(from: Pos2, to: Pos2, button: PointerButton, modifiers: Modifiers) -> anyhow::Result<()> {
    request(&Request::ApplyEvents {
        events: vec![
            egui::Event::PointerMoved(from),
            egui::Event::PointerButton {
                pos: from,
                button,
                pressed: true,
                modifiers,
            },
        ],
    })?;
    request(&Request::ApplyEvents {
        events: vec![egui::Event::PointerMoved(to)],
    })?;
    request(&Request::ApplyEvents {
        events: vec![egui::Event::PointerButton {
            pos: to,
            button,
            pressed: false,
            modifiers,
        }],
    })?;
    println!("ok");
    Ok(())
}

fn tree(filter: Option<&str>) -> anyhow::Result<()> {
    let Response::Tree {
        step,
        pixels_per_point,
        accesskit,
    } = request(&Request::GetTree)?
    else {
        anyhow::bail!("应答类型不对");
    };
    let Some(update) = accesskit else {
        anyhow::bail!("应用还没产出 AccessKit 树");
    };
    println!(
        "step={step} ppp={pixels_per_point} nodes={}",
        update.nodes.len()
    );
    let mut shown = 0usize;
    for (id, node) in &update.nodes {
        let text = node.label().or_else(|| node.value()).unwrap_or("");
        if let Some(f) = filter
            && !text.contains(f)
        {
            continue;
        }
        let rect = node.bounds().map_or_else(
            || "-".to_owned(),
            |r| {
                format!(
                    "{:.0},{:.0} {:.0}x{:.0}",
                    r.x0,
                    r.y0,
                    r.x1 - r.x0,
                    r.y1 - r.y0
                )
            },
        );
        println!("{:>10} {:<16?} {:<22} {text}", id.0, node.role(), rect);
        shown += 1;
    }
    println!("matched {shown}");
    Ok(())
}

fn shot(path: &str) -> anyhow::Result<()> {
    // 按逻辑点分辨率截：出来的像素坐标与 tree 报的包围盒是同一套，
    // 采样点不用再按系统 DPI 换算。
    let Response::Screenshot(png) = request(&Request::GetScreenshot {
        pixels_per_point: Some(1.0),
    })?
    else {
        anyhow::bail!("应答类型不对");
    };
    std::fs::write(path, &png.bytes)?;
    println!("saved {path} {}x{}", png.size[0], png.size[1]);
    Ok(())
}
