//! Keyboard bindings are stored as sparse, named overrides. Defaults travel with the app.
use std::collections::BTreeMap;
use egui::{Context, Event, ImeEvent, Key, KeyboardShortcut, Modifiers, Ui};
use super::{Density, Tokens, State};
use crate::style::{theme_tokens::Font, widgets};

#[derive(Debug, Clone, Copy, Eq, PartialEq, Hash)]
pub enum Action {
    Commands,
    Search,
    Filter,
    Fold,
    FocusMode,
    Back,
    Forward,
    Show,
    Hide,
    HideAll,
    ShowAll,
    Focus,
    Fit,
    FindSetting,
}

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
enum Scope {
    Workbench,
    Viewport,
    Settings,
}
impl Scope {
    fn label(self) -> &'static str {
        match self {
            Self::Workbench => "工作台",
            Self::Viewport => "三维视口",
            Self::Settings => "设置窗口",
        }
    }
    fn overlaps(self, other: Self) -> bool {
        (self == Self::Settings) == (other == Self::Settings)
    }
}

impl Action {
    pub const ALL: [Self; 14] = [
        Self::Commands,
        Self::Search,
        Self::Filter,
        Self::Fold,
        Self::FocusMode,
        Self::Back,
        Self::Forward,
        Self::Show,
        Self::Hide,
        Self::HideAll,
        Self::ShowAll,
        Self::Focus,
        Self::Fit,
        Self::FindSetting,
    ];
    fn info(self) -> (&'static str, &'static str, Scope, Modifiers, Key) {
        use Action::*;
        use Scope::*;
        match self {
            Commands => (
                "commands",
                "打开命令搜索",
                Workbench,
                Modifiers::NONE,
                Key::S,
            ),
            Search => (
                "search",
                "搜索项目构件",
                Workbench,
                Modifiers::COMMAND,
                Key::K,
            ),
            Filter => (
                "filter",
                "筛选模型树",
                Workbench,
                Modifiers::COMMAND,
                Key::F,
            ),
            Fold => (
                "fold",
                "折叠或展开功能区",
                Workbench,
                Modifiers::COMMAND,
                Key::F1,
            ),
            FocusMode => (
                "focus-mode",
                "专注视图",
                Workbench,
                Modifiers::NONE,
                Key::F8,
            ),
            Back => ("back", "后退", Workbench, Modifiers::ALT, Key::ArrowLeft),
            Forward => (
                "forward",
                "前进",
                Workbench,
                Modifiers::ALT,
                Key::ArrowRight,
            ),
            Show => ("show", "显示所选", Viewport, Modifiers::NONE, Key::V),
            Hide => ("hide", "隐藏所选", Viewport, Modifiers::NONE, Key::H),
            HideAll => ("hide-all", "隐藏全部", Viewport, Modifiers::SHIFT, Key::H),
            ShowAll => ("show-all", "显示全部", Viewport, Modifiers::SHIFT, Key::S),
            Focus => ("focus", "定位主项", Viewport, Modifiers::NONE, Key::F),
            Fit => ("fit", "视图适应", Viewport, Modifiers::NONE, Key::Home),
            FindSetting => (
                "find-setting",
                "搜索设置",
                Settings,
                Modifiers::COMMAND,
                Key::F,
            ),
        }
    }
    pub fn default_key(self) -> KeyboardShortcut {
        let (_, _, _, mods, key) = self.info();
        KeyboardShortcut::new(mods, key)
    }
    fn accepts(self, chord: KeyboardShortcut) -> bool {
        if self.default_key() == chord {
            return true;
        }
        let m = chord.modifiers;
        let k = chord.logical_key;
        // Keep native navigation, OS, IME and browser accelerators outside the recorder.
        if m.alt || m.mac_cmd || m.ctrl {
            return false;
        }
        if m.command {
            return m.shift
                && matches!(k, Key::F2 | Key::F3 | Key::F4 | Key::F7 | Key::F8 | Key::F9)
                || !m.shift
                    && matches!(k, Key::F1 | Key::F2 | Key::F3 | Key::F7 | Key::F8 | Key::F9);
        }
        let letter = k.name().len() == 1 && k.name().as_bytes()[0].is_ascii_uppercase();
        (letter && self != Self::FindSetting)
            || matches!(k, Key::F2 | Key::F8 | Key::F9)
            || (!m.shift && self != Self::FindSetting && matches!(k, Key::Home | Key::End))
    }
}

fn canonical(mods: Modifiers, key: Key) -> KeyboardShortcut {
    KeyboardShortcut::new(
        Modifiers {
            command: mods.ctrl || mods.command || mods.mac_cmd,
            shift: mods.shift,
            alt: mods.alt,
            ..Default::default()
        },
        key,
    )
}
fn label(key: KeyboardShortcut) -> String {
    let m = key.modifiers;
    format!(
        "{}{}{}{}",
        if m.command { "Ctrl+" } else { "" },
        if m.alt { "Alt+" } else { "" },
        if m.shift { "Shift+" } else { "" },
        match key.logical_key {
            Key::ArrowLeft => "←",
            Key::ArrowRight => "→",
            k => k.name(),
        }
    )
}
fn parse(value: &str) -> Option<KeyboardShortcut> {
    let mut parts = value.split('+');
    let key = match parts.next_back()? {
        "←" => Key::ArrowLeft,
        "→" => Key::ArrowRight,
        k => Key::from_name(k)?,
    };
    let mut mods = Modifiers::NONE;
    for part in parts {
        match part {
            "Ctrl" => mods.command = true,
            "Shift" => mods.shift = true,
            "Alt" => mods.alt = true,
            _ => return None,
        }
    }
    let chord = KeyboardShortcut::new(mods, key);
    (label(chord) == value).then_some(chord)
}

#[derive(Default, Clone, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(transparent)]
pub struct Bindings(BTreeMap<String, String>);
impl Bindings {
    pub fn key(&self, action: Action) -> KeyboardShortcut {
        self.0
            .get(action.info().0)
            .and_then(|s| parse(s))
            .filter(|&k| action.accepts(k))
            .unwrap_or_else(|| action.default_key())
    }
    pub fn label(&self, action: Action) -> String {
        label(self.key(action))
    }
    fn set(&mut self, action: Action, chord: KeyboardShortcut) {
        if chord == action.default_key() {
            self.0.remove(action.info().0);
        } else {
            self.0.insert(action.info().0.into(), label(chord));
        }
    }
    fn conflict(&self, action: Action) -> Option<Action> {
        Action::ALL.into_iter().find(|&other| {
            action != other
                && action.info().2.overlaps(other.info().2)
                && self.key(action) == self.key(other)
        })
    }
    pub(super) fn valid(&self) -> bool {
        self.0.is_empty()
            || Action::ALL
                .into_iter()
                .all(|action| self.conflict(action).is_none())
    }
    pub(super) fn repair(&mut self) {
        for a in Action::ALL {
            if self.0.contains_key(a.info().0) {
                self.set(a, self.key(a));
            }
        }
        // Removing one corrupt override may expose a second conflict with a default.
        for _ in 0..Action::ALL.len() {
            let Some(a) = Action::ALL
                .into_iter()
                .find(|&a| self.0.contains_key(a.info().0) && self.conflict(a).is_some())
            else {
                break;
            };
            self.0.remove(a.info().0);
        }
    }
    pub(crate) fn pressed(&self, ui: &Ui, action: Action) -> bool {
        let chord = self.key(action);
        ui.input(|i|i.events.iter().any(|e| matches!(e,Event::Key{key,modifiers,pressed:true,repeat:false,..} if canonical(*modifiers,*key)==chord)))
    }
    pub(crate) fn consume(&self, ctx: &Context, action: Action) -> bool {
        if composing(ctx) {
            return false;
        }
        let chord = self.key(action);
        ctx.input_mut(|i| {
            let mut hit = false;
            // Bevy 先发送字符再发送按键，其他后端的顺序相反。只处理相邻的同键文本，
            // 不能吞掉紧随其后的正常键入、粘贴或输入法提交。
            let mut at = 0;
            while at < i.events.len() {
                if !matches!(i.events[at], Event::Key { key, modifiers, pressed: true, repeat: false, .. } if canonical(modifiers, key) == chord) {
                    at += 1;
                    continue;
                }
                hit = true;
                i.events.remove(at);
                let same_text = |e: &Event| matches!(e, Event::Text(text) if text.eq_ignore_ascii_case(chord.logical_key.name()));
                if chord.logical_key.name().len() == 1 {
                    if at > 0 && same_text(&i.events[at - 1]) {
                        at -= 1;
                        i.events.remove(at);
                    } else if i.events.get(at).is_some_and(same_text) {
                        i.events.remove(at);
                    }
                }
            }
            hit
        })
    }
}

pub(crate) fn composing(ctx: &Context) -> bool {
    let id = egui::Id::unique("plant-ime-composition");
    // Web 的隐藏输入框会拿走画布焦点。只要仍在同一编辑框中，预编辑就
    // 属于它。切换编辑框、提交和取消都结束本次组合。
    let owner = ctx.memory(|m| m.focused());
    let old = ctx.data(|m| m.get_temp::<egui::Id>(id));
    let (active, event) = ctx.input(|i| {
        let mut active = old.filter(|&widget| Some(widget) == owner);
        let mut changed = false;
        for e in &i.events {
            if let Event::Ime(ime) = e {
                changed = true;
                match ime {
                    ImeEvent::Preedit { text, .. } if !text.is_empty() => active = owner,
                    ImeEvent::Preedit { .. } | ImeEvent::Commit(_) => active = None,
                    _ => {}
                }
            }
        }
        (active, changed)
    });
    if old != active {
        ctx.data_mut(|m| match active {
            Some(widget) => {
                m.insert_temp(id, widget);
            }
            None => m.remove::<egui::Id>(id),
        });
    }
    active.is_some() || event
}

#[derive(Default)]
pub(super) struct Recorder {
    listening: Option<Action>,
    rejected: Option<Action>,
}
impl Recorder {
    pub(super) fn capture(&mut self, ctx: &Context, bindings: &mut Bindings) -> bool {
        let Some(action) = self.listening else {
            return false;
        };
        if composing(ctx) {
            return true;
        }
        if ctx.input(|i| i.pointer.any_pressed()) {
            *self = Self::default();
            return false;
        }
        let next = ctx.input_mut(|i| {
            let chord = i.events.iter().find_map(|e| match e {
                Event::Key {
                    key,
                    modifiers,
                    repeat: false,
                    pressed: true,
                    ..
                } => Some(canonical(*modifiers, *key)),
                _ => None,
            });
            if chord.is_some() {
                i.events
                    .retain(|e| !matches!(e, Event::Key { pressed: true, .. } | Event::Text(_)));
            }
            chord
        });
        if let Some(chord) = next {
            self.listening = None;
            self.rejected = None;
            if chord.logical_key != Key::Escape {
                if action.accepts(chord) {
                    bindings.set(action, chord);
                } else {
                    self.rejected = Some(action);
                }
            }
            ctx.request_repaint();
        }
        true
    }
}

pub(super) fn editor(ui: &mut Ui, t: &Tokens, d: Density, state: &mut State) {
    let keys = &mut state.draft.shortcuts;
    let recorder = &mut state.recorder;
    ui.label(
        egui::RichText::new("点击键位后按下新组合，Esc 取消录入。编辑文字时暂停工作台快捷键。")
            .font(Font::body(d))
            .color(t.text_secondary),
    );
    let mut last = None;
    for a in Action::ALL {
        let (_, title, scope, _, _) = a.info();
        if last != Some(scope) {
            ui.add_space(d.px(6.));
            ui.label(
                egui::RichText::new(scope.label())
                    .font(Font::meta_strong(d))
                    .color(t.accent),
            );
            last = Some(scope);
        }
        ui.push_id(a,|ui|{
            let conflict=keys.conflict(a);
            let listening=recorder.listening==Some(a);
            let key=if listening {"请按键…".to_owned()} else {keys.label(a)};
            let narrow=ui.available_width()<d.px(300.);
            if narrow {ui.label(title);}
            ui.horizontal(|ui|{
                if !narrow {ui.label(egui::RichText::new(title).font(Font::label(d)).color(t.text_primary));}
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center),|ui|{
                    if ui.add_enabled(keys.key(a)!=a.default_key(), widgets::button(t,d,"").icon(egui_phosphor::regular::ARROW_COUNTER_CLOCKWISE))
                        .on_hover_text(format!("恢复默认键位 {}",label(a.default_key()))).clicked() {
                        keys.set(a,a.default_key()); *recorder=Recorder::default();
                    }
                    if ui.add_sized(egui::vec2(d.px(124.),d.px(26.)),egui::Button::new(egui::RichText::new(&key)
                        .font(Font::meta_strong(d)).color(if conflict.is_some(){t.danger}else if listening{t.accent}else{t.text_primary})).selected(listening))
                        .on_hover_text(format!("重新设置「{title}」")).clicked() {
                        ui.memory_mut(|m|m.stop_text_input());
                        *recorder=Recorder{listening:Some(a),rejected:None};
                    }
                });
            });
            if let Some(other)=conflict {
                ui.colored_label(t.danger,format!("与「{}」冲突，请更换其中一个键位",other.info().1));
            } else if recorder.rejected==Some(a) {
                ui.colored_label(t.warn,"该组合保留给系统、浏览器、输入法或编辑。可用字母、Shift 加字母、F2、F8 或 F9。");
            }
            ui.separator();
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn defaults_and_conflicts_respect_the_window_context() {
        let mut b = Bindings::default();
        assert_eq!(b.key(Action::Filter), b.key(Action::FindSetting));
        assert!(b.valid());
        b.set(Action::Commands, b.key(Action::Hide));
        assert_eq!(b.conflict(Action::Hide), Some(Action::Commands));
        assert!(!b.valid());
        b.set(Action::Hide, Action::Commands.default_key());
        assert!(b.valid());
        let round: Bindings = serde_json::from_str(&serde_json::to_string(&b).unwrap()).unwrap();
        assert_eq!(round, b);
        b.set(Action::Commands, b.key(Action::Show));
        b.repair();
        assert!(b.valid());
        assert_eq!(b.key(Action::Commands), Action::Commands.default_key());
    }
    #[test]
    fn recording_conflicts_block_apply_and_cancel_restores_the_committed_map() {
        use super::super::SettingsAction;
        let mut state = State::default();
        state.open();
        state
            .draft
            .shortcuts
            .set(Action::Commands, Action::Hide.default_key());
        assert!(state.finish(SettingsAction::Ok).is_none() && state.open);
        state
            .draft
            .shortcuts
            .set(Action::Commands, canonical(Modifiers::NONE, Key::J));
        let saved = state.finish(SettingsAction::Apply).unwrap();
        state
            .draft
            .shortcuts
            .set(Action::Show, canonical(Modifiers::NONE, Key::N));
        state.finish(SettingsAction::Cancel);
        assert_eq!(state.saved, saved);
        assert_eq!(state.draft.shortcuts.label(Action::Commands), "J");
        assert_eq!(state.draft.shortcuts.label(Action::Show), "V");
    }

    #[test]
    fn reserved_combinations_are_not_reassigned() {
        for k in [
            Key::W,
            Key::L,
            Key::T,
            Key::R,
            Key::Space,
            Key::K,
            Key::C,
            Key::V,
            Key::F,
            Key::Tab,
        ] {
            assert!(!Action::Show.accepts(canonical(Modifiers::CTRL, k)));
        }
        assert!(!Action::Show.accepts(canonical(Modifiers::ALT, Key::ArrowLeft)));
        assert!(!Action::FindSetting.accepts(canonical(Modifiers::NONE, Key::A)));
        for a in Action::ALL {
            assert_eq!(parse(&label(a.default_key())), Some(a.default_key()));
        }
    }
    #[test]
    fn search_shortcut_only_suppresses_its_own_text_event() {
        let key = |modifiers| Event::Key {
            key: Key::K,
            modifiers,
            physical_key: None,
            pressed: true,
            repeat: false,
        };
        for order in [0, 1, 2] {
            let ctx = Context::default();
            let mut events = vec![key(Modifiers::CTRL)];
            if order < 2 {
                events.insert(order, Event::Text("k".into()));
            }
            events.extend([
                key(Modifiers::NONE),
                Event::Text("k".into()),
                Event::Paste("/1RX-345".into()),
            ]);
            ctx.run_ui(egui::RawInput { events, ..Default::default() }, |ui| {
                assert!(Bindings::default().consume(ui.ctx(), Action::Search));
                ui.input(|i| {
                    assert!(matches!(&i.events[..], [Event::Key {..}, Event::Text(k), Event::Paste(text)] if k == "k" && text == "/1RX-345"));
                });
            }).textures_delta.clear();
        }
    }

    #[test]
    fn composition_follows_the_editor_across_canvas_blur_but_never_another_field() {
        let ctx = Context::default();
        let first = egui::Id::unique("name-editor");
        let second = egui::Id::unique("filter-editor");
        for other in [Some(second), None] {
            for step in 0..=2 {
                ctx.begin_pass(egui::RawInput {
                    focused: false,
                    events: if step == 0 {
                        vec![Event::Ime(ImeEvent::Preedit {
                            text: "guan".into(),
                            active_range_chars: None,
                        })]
                    } else {
                        vec![]
                    },
                    ..Default::default()
                });
                ctx.memory_mut(|m| match if step < 2 { Some(first) } else { other } {
                    Some(id) => m.request_focus(id),
                    None => m.surrender_focus(first),
                });
                assert_eq!(composing(&ctx), step < 2);
                ctx.end_pass().textures_delta.clear();
            }
        }
    }

    #[test]
    fn composition_and_repeats_do_not_leak_into_commands() {
        let ctx = Context::default();
        let b = Bindings::default();
        let key = |repeat| Event::Key {
            key: Key::S,
            modifiers: Modifiers::NONE,
            physical_key: None,
            pressed: true,
            repeat,
        };
        let ime = |text: &str| {
            Event::Ime(ImeEvent::Preedit {
                text: text.into(),
                active_range_chars: None,
            })
        };
        for (events, expected) in [
            (vec![ime("中"), key(false)], false),
            (vec![key(false)], false),
            (vec![ime(""), key(false)], false),
            (vec![key(true)], false),
            (vec![key(false), Event::Text("s".into())], true),
        ] {
            let mut events = events;
            // egui derives repeat from held keys. Release only before the final fresh press.
            if expected {
                events.insert(
                    0,
                    Event::Key {
                        key: Key::S,
                        modifiers: Modifiers::NONE,
                        physical_key: None,
                        pressed: false,
                        repeat: false,
                    },
                );
            }
            let input = egui::RawInput {
                events,
                focused: true,
                ..Default::default()
            };
            ctx.run_ui(input, |ui| {
                let events = ui.input(|i| i.events.clone());
                assert_eq!(
                    b.consume(ui.ctx(), Action::Commands),
                    expected,
                    "{events:?}"
                );
                assert!(!b.consume(ui.ctx(), Action::Commands));
                if expected {
                    assert!(!ui.input(|i| i.events.iter().any(|e| matches!(e, Event::Text(_)))));
                }
            })
            .textures_delta
            .clear();
        }
    }
}
