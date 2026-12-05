use crate::{
    config::{DEFAULT_TITLE, SLOTS, Settings, parse_binding},
    platform::{Rect, ThumbSpec, Window, WindowId},
};
use eframe::egui;
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState, hotkey::HotKey};
use std::{
    collections::{BTreeMap, HashSet},
    sync::mpsc::{self, Receiver},
    time::Instant,
};

pub struct Client {
    pub window: Window,
    pub slot: Option<usize>,
}

#[derive(Default)]
pub struct Clients {
    pub entries: BTreeMap<WindowId, Client>,
    hidden: HashSet<WindowId>,
    pub suppressed: usize,
}

pub fn matches_title(title: &str, prefix: &str) -> bool {
    let (title, prefix) = (title.trim().to_lowercase(), prefix.trim().to_lowercase());
    title.strip_prefix(&prefix).is_some_and(|suffix| {
        suffix.is_empty()
            || suffix
                .trim_start()
                .starts_with([':', '-', '–', '—', '(', '['])
    })
}

impl Clients {
    pub fn reconcile(&mut self, windows: Vec<Window>, prefix: &str) {
        let all: HashSet<_> = windows.iter().map(|w| w.id).collect();
        self.hidden.retain(|id| all.contains(id));
        let eligible: BTreeMap<_, _> = windows
            .into_iter()
            .filter(|w| matches_title(&w.title, prefix))
            .map(|w| (w.id, w))
            .collect();
        self.suppressed = eligible
            .keys()
            .filter(|id| self.hidden.contains(id))
            .count();
        self.entries
            .retain(|id, _| eligible.contains_key(id) && !self.hidden.contains(id));
        let mut used = [false; SLOTS];
        for slot in self.entries.values().filter_map(|client| client.slot) {
            used[slot] = true;
        }
        for (id, window) in eligible {
            if self.hidden.contains(&id) {
                continue;
            }
            if let Some(client) = self.entries.get_mut(&id) {
                client.window = window;
                if client.slot.is_none() {
                    client.slot = next_slot(&mut used);
                }
            } else {
                self.entries.insert(
                    id,
                    Client {
                        window,
                        slot: next_slot(&mut used),
                    },
                );
            }
        }
    }

    pub fn hide(&mut self, id: WindowId) {
        self.hidden.insert(id);
        self.entries.remove(&id);
        self.suppressed += 1;
    }

    pub fn unhide(&mut self) {
        self.hidden.clear();
    }
}

fn next_slot(used: &mut [bool; SLOTS]) -> Option<usize> {
    let (slot, occupied) = used.iter_mut().enumerate().find(|(_, taken)| !**taken)?;
    *occupied = true;
    Some(slot)
}

pub struct Hotkeys {
    manager: Result<GlobalHotKeyManager, String>,
    registered: [Option<HotKey>; SLOTS],
    pub errors: [Option<String>; SLOTS],
    last_press: [Option<Instant>; SLOTS],
    events: Receiver<GlobalHotKeyEvent>,
}

impl Hotkeys {
    /// Hotkey events wake the UI so it does not need to poll for them.
    pub fn new(available: bool, ctx: &egui::Context) -> Self {
        let (sender, events) = mpsc::channel();
        let ctx = ctx.clone();
        GlobalHotKeyEvent::set_event_handler(Some(move |event| {
            if sender.send(event).is_ok() {
                ctx.request_repaint();
            }
        }));
        Self {
            manager: if available {
                GlobalHotKeyManager::new().map_err(|e| e.to_string())
            } else {
                Err("Desktop window management is unavailable in this session.".into())
            },
            registered: Default::default(),
            errors: Default::default(),
            last_press: Default::default(),
            events,
        }
    }

    pub fn apply(&mut self, settings: &Settings) {
        let keys = settings
            .hotkeys
            .each_ref()
            .map(|s| parse_binding(s).ok().flatten());
        self.errors = Default::default();
        let manager = match &self.manager {
            Ok(manager) => manager,
            Err(error) => {
                for (i, key) in keys.iter().enumerate() {
                    if key.is_some() {
                        self.errors[i] = Some(format!("Hotkeys unavailable: {error}"));
                    }
                }
                return;
            }
        };
        for (i, key) in self.registered.iter_mut().enumerate() {
            if *key != keys[i]
                && let Some(old) = *key
            {
                match manager.unregister(old) {
                    Ok(()) => *key = None,
                    Err(error) => self.errors[i] = Some(format!("Cannot unregister: {error}")),
                }
            }
        }
        for (i, key) in keys.into_iter().enumerate() {
            if self.registered[i].is_none()
                && let Some(key) = key
            {
                match manager.register(key) {
                    Ok(()) => self.registered[i] = Some(key),
                    Err(global_hotkey::Error::AlreadyRegistered(_)) => {
                        self.errors[i] = Some(
                            "Another app, or another running WoW Preview, already uses this combination. Close it or choose a different one.".into(),
                        )
                    }
                    Err(error) => self.errors[i] = Some(format!("Cannot register: {error}")),
                }
            }
        }
        // Do not process a queued event using an updated binding.
        for _ in self.events.try_iter() {}
    }

    pub fn pressed(&mut self) -> Vec<usize> {
        let mut slots = Vec::new();
        for event in self.events.try_iter().take(32) {
            if event.state != HotKeyState::Pressed {
                continue;
            }
            if let Some(i) = self.registered.iter().enumerate().position(|(i, key)| {
                self.errors[i].is_none() && key.is_some_and(|key| key.id() == event.id)
            }) && self.last_press[i].is_none_or(|t| t.elapsed().as_millis() >= 250)
            {
                slots.push(i);
                self.last_press[i] = Some(Instant::now());
            }
        }
        slots
    }
}

/// Thumbnail positions follow a client by its title when it is unique, otherwise by its hotkey slot.
/// Unmodified WoW clients share one title, so slots keep their layout stable.
pub fn layout_key(clients: &Clients, id: WindowId) -> Option<String> {
    let client = clients.entries.get(&id)?;
    let title = &client.window.title;
    let unique = clients
        .entries
        .values()
        .filter(|other| &other.window.title == title)
        .count()
        == 1;
    if unique && !title.eq_ignore_ascii_case(DEFAULT_TITLE) {
        Some(format!("title:{title}"))
    } else {
        client.slot.map(|slot| format!("slot:{}", slot + 1))
    }
}

/// Clients without a saved position are tiled edge to edge, four per row, like a fresh EVE-O layout.
pub fn default_position(index: usize, size: [u32; 2]) -> [i32; 2] {
    let (column, row) = ((index % 4) as i32, (index / 4) as i32);
    [16 + column * size[0] as i32, 16 + row * size[1] as i32]
}

/// Snaps a dropped thumbnail's edges to nearby thumbnail edges, as EVE-O Preview does.
pub fn snap(position: [i32; 2], size: [u32; 2], others: &[Rect]) -> [i32; 2] {
    let (w, h) = (size[0] as i32, size[1] as i32);
    let threshold = [(w / 10).max(20), (h / 10).max(20)];
    let mut best = [None::<(i32, i32)>; 2];
    for other in others {
        let (ow, oh) = (other.width as i32, other.height as i32);
        let candidates = [
            [other.x, other.x + ow, other.x - w, other.x + ow - w],
            [other.y, other.y + oh, other.y - h, other.y + oh - h],
        ];
        // Only snap along an axis when the rectangles are near each other on the other axis.
        let near = [
            position[1] < other.y + oh + threshold[1] && other.y < position[1] + h + threshold[1],
            position[0] < other.x + ow + threshold[0] && other.x < position[0] + w + threshold[0],
        ];
        for axis in 0..2 {
            if !near[axis] {
                continue;
            }
            for target in candidates[axis] {
                let distance = (target - position[axis]).abs();
                if distance <= threshold[axis] && best[axis].is_none_or(|(d, _)| distance < d) {
                    best[axis] = Some((distance, target));
                }
            }
        }
    }
    [
        best[0].map_or(position[0], |(_, x)| x),
        best[1].map_or(position[1], |(_, y)| y),
    ]
}

/// The thumbnails that should be on screen, in slot order.
pub fn thumb_specs(clients: &Clients, settings: &Settings) -> Vec<ThumbSpec> {
    let any_active = clients.entries.values().any(|c| c.window.active);
    if settings.pause_previews || (settings.hide_when_inactive && !any_active) {
        return Vec::new();
    }
    let size = settings.thumbnail_size.map(u32::from);
    let mut ordered: Vec<_> = clients.entries.iter().collect();
    ordered.sort_by_key(|(id, c)| (c.slot.unwrap_or(usize::MAX), **id));
    ordered
        .into_iter()
        .enumerate()
        .filter(|(_, (_, c))| !(settings.hide_active && c.window.active))
        .map(|(index, (&id, client))| {
            let [x, y] = layout_key(clients, id)
                .and_then(|key| settings.layout.get(&key).copied())
                .unwrap_or_else(|| default_position(index, size));
            let slot = client
                .slot
                .map_or(String::new(), |n| format!("{} · ", n + 1));
            ThumbSpec {
                id,
                label: format!("{slot}{}", client.window.title),
                rect: Rect {
                    x,
                    y,
                    width: size[0],
                    height: size[1],
                },
                active: client.window.active,
                minimized: client.window.minimized,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn window(n: usize, title: &str) -> Window {
        Window {
            id: WindowId::test_id(n),
            title: title.into(),
            active: false,
            minimized: false,
        }
    }

    #[test]
    fn matching_is_anchored_and_configurable() {
        let prefix = "World of Warcraft";
        assert!(matches_title("world of warcraft", prefix));
        assert!(matches_title("World of Warcraft [Test]", prefix));
        assert!(!matches_title("Guide to World of Warcraft", prefix));
        assert!(!matches_title("World of Warcraftish", prefix));
        assert!(!matches_title("World of Warcraft guide", prefix));
        assert!(matches_title("Demo Client - A", "Demo Client"));
    }

    #[test]
    fn tracks_distinct_clients_across_changes() {
        let mut clients = Clients::default();
        let first = window(1, "Test Client");
        let second = window(2, "Test Client");
        clients.reconcile(vec![second.clone(), first.clone()], "Test Client");
        assert_eq!(clients.entries[&first.id].slot, Some(0));
        assert_eq!(clients.entries[&second.id].slot, Some(1));
        clients.reconcile(vec![window(2, "Test Client - Renamed")], "Test Client");
        assert!(!clients.entries.contains_key(&first.id));
        assert_eq!(clients.entries[&second.id].slot, Some(1));
        clients.hide(second.id);
        clients.reconcile(vec![second.clone()], "Test Client");
        assert!(clients.entries.is_empty());
        assert_eq!(clients.suppressed, 1);
        clients.reconcile(vec![], "Test Client");
        clients.reconcile(vec![second.clone()], "Test Client");
        assert_eq!(clients.entries[&second.id].slot, Some(0));
    }

    #[test]
    fn layout_keys_prefer_unique_titles_then_slots() {
        let mut clients = Clients::default();
        clients.reconcile(
            vec![
                window(1, "World of Warcraft"),
                window(2, "World of Warcraft"),
                window(3, "World of Warcraft - Thrall"),
            ],
            "World of Warcraft",
        );
        let key = |n| layout_key(&clients, WindowId::test_id(n));
        assert_eq!(key(1).as_deref(), Some("slot:1"));
        assert_eq!(key(2).as_deref(), Some("slot:2"));
        assert_eq!(key(3).as_deref(), Some("title:World of Warcraft - Thrall"));
    }

    #[test]
    fn dropped_thumbnails_snap_to_neighbours() {
        let size = [384, 216];
        let anchor = Rect {
            x: 100,
            y: 100,
            width: 384,
            height: 216,
        };
        // Dropped slightly right of and below the anchor's right edge: docks flush.
        assert_eq!(snap([495, 110], size, &[anchor]), [484, 100]);
        // Far away: untouched.
        assert_eq!(snap([1200, 900], size, &[anchor]), [1200, 900]);
        // Default tiling is edge to edge.
        assert_eq!(default_position(5, [384, 216]), [16 + 384, 16 + 216]);
    }

    #[test]
    fn specs_respect_visibility_settings_and_saved_layout() {
        let mut clients = Clients::default();
        let mut active = window(2, "World of Warcraft");
        active.active = true;
        clients.reconcile(
            vec![window(1, "World of Warcraft"), active],
            "World of Warcraft",
        );
        let mut settings = Settings::default();
        settings.layout.insert("slot:1".into(), [700, 50]);
        let specs = thumb_specs(&clients, &settings);
        assert_eq!(specs.len(), 2);
        assert_eq!([specs[0].rect.x, specs[0].rect.y], [700, 50]);
        assert!(specs[1].active && specs[1].label.starts_with("2 · "));
        settings.hide_active = true;
        assert_eq!(thumb_specs(&clients, &settings).len(), 1);
        settings.pause_previews = true;
        assert!(thumb_specs(&clients, &settings).is_empty());
    }
}
