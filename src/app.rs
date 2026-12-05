use crate::{
    config::{SLOTS, Settings, parse_binding},
    platform::{Backend, Native, Preview, Window, WindowId},
};
use eframe::egui;
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState, hotkey::HotKey};
use std::{
    collections::{BTreeMap, HashSet},
    sync::mpsc::{self, Receiver, SyncSender},
    time::Instant,
};

pub struct Client {
    pub window: Window,
    pub slot: Option<usize>,
    pub generation: u64,
}

#[derive(Default)]
pub struct Clients {
    pub entries: BTreeMap<WindowId, Client>,
    hidden: HashSet<WindowId>,
    pub suppressed: usize,
    generation: u64,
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
                self.generation += 1;
                self.entries.insert(
                    id,
                    Client {
                        window,
                        slot: next_slot(&mut used),
                        generation: self.generation,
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

pub struct CaptureRequest {
    pub id: WindowId,
    pub generation: u64,
    pub epoch: u64,
    pub title: String,
}

pub struct CaptureWorker {
    pub requests: SyncSender<CaptureRequest>,
    pub results: Receiver<(CaptureRequest, Result<Preview, String>)>,
}

impl CaptureWorker {
    /// Results wake the UI, so it never polls for a pending capture.
    pub fn start(ctx: &egui::Context) -> std::io::Result<Self> {
        let ctx = ctx.clone();
        let (requests, input) = mpsc::sync_channel::<CaptureRequest>(1);
        let (output, results) = mpsc::sync_channel(1);
        std::thread::Builder::new()
            .name("window-preview".into())
            .spawn(move || {
                let backend = Native::open();
                while let Ok(request) = input.recv() {
                    let result = backend
                        .as_ref()
                        .map_err(Clone::clone)
                        .and_then(|native| native.preview(request.id, &request.title));
                    if output.send((request, result)).is_err() {
                        break;
                    }
                    ctx.request_repaint();
                }
            })?;
        Ok(Self { requests, results })
    }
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
        let generation = clients.entries[&second.id].generation;
        clients.reconcile(vec![window(2, "Test Client - Renamed")], "Test Client");
        assert!(!clients.entries.contains_key(&first.id));
        assert_eq!(clients.entries[&second.id].slot, Some(1));
        assert_eq!(clients.entries[&second.id].generation, generation);
        clients.hide(second.id);
        clients.reconcile(vec![second.clone()], "Test Client");
        assert!(clients.entries.is_empty());
        assert_eq!(clients.suppressed, 1);
        clients.reconcile(vec![], "Test Client");
        clients.reconcile(vec![second.clone()], "Test Client");
        assert_ne!(clients.entries[&second.id].generation, generation);
    }
}
