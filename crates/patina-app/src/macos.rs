//! The native Mac app: the menu bar in the system menu bar (NSMenu) rather
//! than drawn in the window, built from the same command registry as the
//! in-window menus that Linux and the browser keep.
//!
//! The menus follow Apple's layout: the app menu (About, Settings, Services,
//! Hide, Quit), then the registry's File, Edit, View, Go, Annotate, Analyze,
//! Compare and Review menus, then Window and Help. File adds Open Recent
//! and Close Window (⌘W) after Open…. Commands with a Command-key
//! shortcut get it as the item's key equivalent, so the menu shows it and
//! takes the key. Single-key shortcuts (M for Move, + to zoom) stay with
//! egui: a key equivalent without Command would fire while typing in a text
//! field.
//!
//! The menu takes Command-key presses before the window sees them. When a
//! text field has focus, those for Copy, Cut, Paste, Select All, Undo and
//! Redo are handed back to egui as the text events they stand for, so text
//! editing works as in any Mac app.

use std::path::PathBuf;
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Mutex, OnceLock};

use egui::{Key, KeyboardShortcut};
use muda::accelerator::{Key as MKey, KeyAccelerator, Modifiers as MMods, NamedKey};
use muda::{CheckMenuItem, IsMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem, Submenu};
use patina_api::{Menu as AppMenu, Registry};

/// Files opened from Finder or the Dock and not yet taken by the viewer.
static OPENED: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());
/// The viewer's context, to wake it when a file is opened.
static CONTEXT: OnceLock<egui::Context> = OnceLock::new();

/// Take files opened from Finder (double-click, Open With) or dropped on
/// the Dock icon, and `patina://` links. Call after the event loop is built and before it runs, so
/// the files that launched the app are caught too.
pub fn install_open_files_handler() -> bool {
    patina_macos::install_open_files_handler(Box::new(|paths| {
        OPENED
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .extend(paths);
        if let Some(ctx) = CONTEXT.get() {
            ctx.request_repaint();
        }
    }))
}

/// Wake `ctx` when a file is opened from Finder.
pub fn watch_opened_files(ctx: &egui::Context) {
    let _ = CONTEXT.set(ctx.clone());
    // Files that launched the app arrived before there was a context.
    ctx.request_repaint();
}

/// The files opened from Finder since the last call.
pub fn take_opened_files() -> Vec<PathBuf> {
    std::mem::take(&mut *OPENED.lock().unwrap_or_else(|e| e.into_inner()))
}

/// Something the person chose in the menu bar.
#[derive(Debug, Clone, PartialEq)]
pub enum MenuAction {
    /// A registry command, by id.
    Command(String),
    /// A registry command with arguments: an Open Recent item.
    Run(String, serde_json::Value),
    /// File > Close Window (⌘W): the window is the app, so this is Quit's
    /// path out, which saves the project.
    CloseWindow,
    About,
    Settings,
    Help,
    Quit,
}

enum Entry {
    Plain(MenuItem),
    Check(CheckMenuItem),
}

struct CommandItem {
    id: &'static str,
    text: String,
    entry: Entry,
    /// The key equivalent, if the item has one.
    shortcut: Option<KeyboardShortcut>,
    enabled: bool,
    checked: bool,
}

pub struct NativeMenu {
    /// Kept alive: dropping it would take the menu bar away.
    _menu: Menu,
    items: Vec<CommandItem>,
    rx: Receiver<MenuEvent>,
    /// File > Open Recent, rebuilt when the list changes.
    recent: Submenu,
    recent_items: Vec<crate::viewer::RecentItem>,
}

const ABOUT: &str = "app.about";
const SETTINGS: &str = "app.settings";
const QUIT: &str = "app.quit";
const HELP: &str = "help.docs";
const CLOSE_WINDOW: &str = "app.close-window";
const COMMAND_PREFIX: &str = "cmd:";
const RECENT_PREFIX: &str = "recent:";

impl NativeMenu {
    /// Build the menu bar and install it. `checkable` says which commands
    /// are toggles (they get a tick); `group` which group a command is in,
    /// for separators. Must run on the main thread.
    pub fn install(
        registry: &Registry,
        ctx: &egui::Context,
        checkable: impl Fn(&str) -> bool,
        group: impl Fn(&str) -> &str,
    ) -> Self {
        let (tx, rx) = channel();
        let ctx = ctx.clone();
        MenuEvent::set_event_handler(Some(std::sync::Arc::new(move |e: MenuEvent| {
            let _ = tx.send(e);
            // The app may be idle; wake it to handle the choice.
            ctx.request_repaint();
        })));

        let menu = Menu::new();
        let mut items = Vec::new();
        let recent = Submenu::new("Open Recent", true);
        append(&recent, &MenuItem::new("No recent items", false, None));

        let app = Submenu::new("Patina", true);
        let cmd = |key: Key| KeyboardShortcut::new(egui::Modifiers::COMMAND, key);
        append(&app, &item(ABOUT, "About Patina", None));
        append(&app, &PredefinedMenuItem::separator());
        append(&app, &item(SETTINGS, "Settings…", Some(&cmd(Key::Comma))));
        append(&app, &PredefinedMenuItem::separator());
        append(&app, &PredefinedMenuItem::services(None));
        append(&app, &PredefinedMenuItem::separator());
        append(&app, &PredefinedMenuItem::hide(Some("Hide Patina")));
        append(&app, &PredefinedMenuItem::hide_others(None));
        append(&app, &PredefinedMenuItem::show_all(None));
        append(&app, &PredefinedMenuItem::separator());
        // Not the predefined Quit, which ends the process at once: this one
        // closes the window, so the project is saved on the way out.
        append(&app, &item(QUIT, "Quit Patina", Some(&cmd(Key::Q))));
        append_menu(&menu, &app);

        for m in AppMenu::ALL {
            let sub = Submenu::new(m.title(), true);
            let mut last_group: Option<String> = None;
            for c in registry.in_menu(m) {
                let g = group(c.id).to_owned();
                if last_group.as_ref().is_some_and(|l| *l != g) {
                    append(&sub, &PredefinedMenuItem::separator());
                }
                last_group = Some(g);
                let shortcut = c.shortcuts.iter().find(|s| has_command(s)).copied();
                let accel = shortcut.as_ref().and_then(accelerator);
                let shortcut = shortcut.filter(|_| accel.is_some());
                let id = format!("{COMMAND_PREFIX}{}", c.id);
                let entry = if checkable(c.id) {
                    let it = CheckMenuItem::with_id(id, label(c.label), true, false, None);
                    if let Err(e) = it.set_key_accelerator(accel) {
                        log::warn!("menu: {e}");
                    }
                    append(&sub, &it);
                    Entry::Check(it)
                } else {
                    let it = MenuItem::with_id(id, label(c.label), true, None);
                    if let Err(e) = it.set_key_accelerator(accel) {
                        log::warn!("menu: {e}");
                    }
                    append(&sub, &it);
                    Entry::Plain(it)
                };
                items.push(CommandItem {
                    id: c.id,
                    text: c.label.to_owned(),
                    entry,
                    shortcut,
                    enabled: true,
                    checked: false,
                });
                // Apple's File layout: Open…, Open Recent, then Close.
                if c.id == "file.open" {
                    append(&sub, &recent);
                    append(&sub, &PredefinedMenuItem::separator());
                    append(
                        &sub,
                        &item(CLOSE_WINDOW, "Close Window", Some(&cmd(Key::W))),
                    );
                }
            }
            if m == AppMenu::View {
                append(&sub, &PredefinedMenuItem::separator());
                append(&sub, &PredefinedMenuItem::fullscreen(None));
            }
            append_menu(&menu, &sub);
        }

        let window = Submenu::new("Window", true);
        append(&window, &PredefinedMenuItem::minimize(None));
        append(&window, &PredefinedMenuItem::maximize(Some("Zoom")));
        append(&window, &PredefinedMenuItem::separator());
        append(&window, &PredefinedMenuItem::bring_all_to_front(None));
        append_menu(&menu, &window);

        let help = Submenu::new("Help", true);
        append(&help, &item(HELP, "Patina Help", None));
        append_menu(&menu, &help);

        menu.init_for_nsapp();
        window.set_as_windows_menu_for_nsapp();
        help.set_as_help_menu_for_nsapp();

        Self {
            _menu: menu,
            items,
            rx,
            recent,
            recent_items: Vec::new(),
        }
    }

    /// Bring File > Open Recent up to date. Only a change reaches AppKit.
    pub fn set_recent(&mut self, list: Vec<crate::viewer::RecentItem>) {
        if list == self.recent_items {
            return;
        }
        for _ in 0..self.recent.items().len() {
            self.recent.remove_at(0);
        }
        if list.is_empty() {
            append(&self.recent, &MenuItem::new("No recent items", false, None));
        }
        for (i, it) in list.iter().enumerate() {
            let id = format!("{RECENT_PREFIX}{i}");
            append(
                &self.recent,
                &MenuItem::with_id(id, label(&it.label), true, None),
            );
        }
        self.recent_items = list;
    }

    /// Bring the items up to date: `state(id)` gives whether a command can
    /// run now and, for toggles, whether it is on. Only changes reach
    /// AppKit.
    pub fn sync(&mut self, state: impl Fn(&str) -> (bool, bool)) {
        for it in &mut self.items {
            let (enabled, checked) = state(it.id);
            if enabled != it.enabled {
                it.enabled = enabled;
                match &it.entry {
                    Entry::Plain(m) => m.set_enabled(enabled),
                    Entry::Check(m) => m.set_enabled(enabled),
                }
            }
            if let Entry::Check(m) = &it.entry
                && checked != it.checked
            {
                it.checked = checked;
                m.set_checked(checked);
            }
        }
    }

    /// Name the change Undo or Redo is about: "Undo Add tag Rescan".
    pub fn rename(&mut self, id: &str, verb: &str, change: Option<String>) {
        let text = change.map_or_else(|| verb.to_owned(), |c| format!("{verb} {c}"));
        for it in self.items.iter_mut().filter(|it| it.id == id) {
            if let Entry::Plain(m) = &it.entry
                && it.text != text
            {
                m.set_text(label(&text));
                it.text.clone_from(&text);
            }
        }
    }

    /// The choices made since the last call. With `text_focus` (a text
    /// field has keyboard focus), a command whose key equivalent is a text
    /// editing key comes back in `text_events` as the egui events for it
    /// instead, and the command does not run.
    pub fn take(
        &mut self,
        text_focus: bool,
        text_events: &mut Vec<egui::Event>,
    ) -> Vec<MenuAction> {
        let mut out = Vec::new();
        while let Ok(e) = self.rx.try_recv() {
            let id = e.id().as_ref();
            let action = match id {
                ABOUT => MenuAction::About,
                SETTINGS => MenuAction::Settings,
                QUIT => MenuAction::Quit,
                HELP => MenuAction::Help,
                CLOSE_WINDOW => MenuAction::CloseWindow,
                other => match other.strip_prefix(COMMAND_PREFIX) {
                    Some(cmd) => {
                        let it = self.items.iter().find(|i| i.id == cmd);
                        // A tick menu item flips its own tick when chosen;
                        // the next sync puts the true state back.
                        if let Some(CommandItem {
                            entry: Entry::Check(m),
                            checked,
                            ..
                        }) = it
                        {
                            m.set_checked(*checked);
                        }
                        if text_focus
                            && let Some(ev) = it
                                .and_then(|i| i.shortcut.as_ref())
                                .and_then(text_edit_events)
                        {
                            text_events.extend(ev);
                            continue;
                        }
                        MenuAction::Command(cmd.to_owned())
                    }
                    // An Open Recent item, by its place in the list.
                    None => match other
                        .strip_prefix(RECENT_PREFIX)
                        .and_then(|n| n.parse::<usize>().ok())
                        .and_then(|i| self.recent_items.get(i))
                    {
                        Some(it) => MenuAction::Run(it.command.to_owned(), it.args.clone()),
                        None => continue,
                    },
                },
            };
            out.push(action);
        }
        out
    }
}

/// A plain item with an id of Patina's own and an optional shortcut.
fn item(id: &str, text: &str, shortcut: Option<&KeyboardShortcut>) -> MenuItem {
    let it = MenuItem::with_id(id, text, true, None);
    if let Err(e) = it.set_key_accelerator(shortcut.and_then(accelerator)) {
        log::warn!("menu: {e}");
    }
    it
}

/// Menu titles treat `&` as a mnemonic marker (on Windows); `&&` is a
/// literal one.
fn label(text: &str) -> String {
    text.replace('&', "&&")
}

fn append(sub: &Submenu, item: &dyn IsMenuItem) {
    if let Err(e) = sub.append(item) {
        log::warn!("menu: {e}");
    }
}

fn append_menu(menu: &Menu, sub: &Submenu) {
    if let Err(e) = menu.append(sub) {
        log::warn!("menu: {e}");
    }
}

fn has_command(s: &KeyboardShortcut) -> bool {
    s.modifiers.command || s.modifiers.mac_cmd
}

/// The key equivalent for a Command-key shortcut.
fn accelerator(s: &KeyboardShortcut) -> Option<KeyAccelerator> {
    if !has_command(s) {
        return None;
    }
    let mut mods = MMods::META;
    if s.modifiers.shift {
        mods |= MMods::SHIFT;
    }
    if s.modifiers.alt {
        mods |= MMods::ALT;
    }
    if s.modifiers.ctrl && !s.modifiers.command {
        mods |= MMods::CONTROL;
    }
    let key = match s.logical_key {
        Key::Backspace => MKey::Named(NamedKey::Backspace),
        Key::Delete => MKey::Named(NamedKey::Delete),
        Key::Enter => MKey::Named(NamedKey::Enter),
        Key::Escape => MKey::Named(NamedKey::Escape),
        Key::Tab => MKey::Named(NamedKey::Tab),
        Key::ArrowLeft => MKey::Named(NamedKey::ArrowLeft),
        Key::ArrowRight => MKey::Named(NamedKey::ArrowRight),
        Key::ArrowUp => MKey::Named(NamedKey::ArrowUp),
        Key::ArrowDown => MKey::Named(NamedKey::ArrowDown),
        k => {
            let sym = k.symbol_or_name();
            let mut chars = sym.chars();
            match (chars.next(), chars.next()) {
                (Some(c), None) => MKey::Character(c.to_lowercase().collect()),
                _ => return None,
            }
        }
    };
    Some(KeyAccelerator::new(mods, key))
}

/// The egui events a text field expects for a text editing shortcut, or
/// `None` for any other shortcut.
fn text_edit_events(s: &KeyboardShortcut) -> Option<Vec<egui::Event>> {
    let m = s.modifiers;
    let plain_cmd = has_command(s) && !m.alt && !m.ctrl;
    if !plain_cmd {
        return None;
    }
    let key_press = |key: Key| {
        let modifiers = egui::Modifiers {
            mac_cmd: true,
            command: true,
            shift: m.shift,
            ..Default::default()
        };
        vec![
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
        ]
    };
    match (s.logical_key, m.shift) {
        (Key::C, false) => Some(vec![egui::Event::Copy]),
        (Key::X, false) => Some(vec![egui::Event::Cut]),
        (Key::V, false) => Some(
            patina_macos::pasteboard_text()
                .map(egui::Event::Paste)
                .into_iter()
                .collect(),
        ),
        (Key::A, false) | (Key::Z, _) | (Key::Y, false) => Some(key_press(s.logical_key)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_shortcuts_become_key_equivalents() {
        let undo = KeyboardShortcut::new(egui::Modifiers::COMMAND, Key::Z);
        assert!(accelerator(&undo).is_some());
        let zoom_in = KeyboardShortcut::new(egui::Modifiers::NONE, Key::Plus);
        assert!(
            accelerator(&zoom_in).is_none(),
            "single keys stay with egui"
        );
    }

    #[test]
    fn text_shortcuts_go_back_to_the_text_field() {
        let copy = KeyboardShortcut::new(egui::Modifiers::COMMAND, Key::C);
        assert_eq!(text_edit_events(&copy), Some(vec![egui::Event::Copy]));
        let redo = KeyboardShortcut::new(egui::Modifiers::COMMAND | egui::Modifiers::SHIFT, Key::Z);
        assert!(matches!(
            text_edit_events(&redo).as_deref(),
            Some([egui::Event::Key { key: Key::Z, pressed: true, modifiers, .. }, ..]) if modifiers.shift
        ));
        let open = KeyboardShortcut::new(egui::Modifiers::COMMAND, Key::O);
        assert_eq!(text_edit_events(&open), None);
    }
}
