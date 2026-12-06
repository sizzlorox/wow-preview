use crate::{
    theme::{self, Tone},
    wtf::{self, Backup, Character, Install, Item, Request},
};
use eframe::egui::{self, RichText};
use std::{collections::BTreeSet, path::PathBuf, time::SystemTime};

/// The Settings → Sync tab: copies settings between WoW accounts or characters of one install.
pub struct SyncPanel {
    folder: String,
    loaded: bool,
    installs: Vec<Install>,
    install: usize,
    accounts: Vec<String>,
    source: Option<String>,
    targets: BTreeSet<String>,
    items: [bool; Item::ACCOUNT.len()],
    by_character: bool,
    characters: Vec<Character>,
    character: Option<Vec<String>>,
    character_targets: BTreeSet<Vec<String>>,
    character_items: [bool; Item::CHARACTER.len()],
    addons: Vec<String>,
    chosen_addons: BTreeSet<String>,
    disable_server_sync: bool,
    clients_closed: bool,
    sync_disabled: bool,
    backups: Vec<Backup>,
    status: Option<(Tone, String)>,
}

fn hint(ui: &mut egui::Ui, text: &str) {
    ui.label(RichText::new(text).small().color(theme::MUTED));
}

impl SyncPanel {
    pub fn new(folder: &str) -> Self {
        Self {
            folder: folder.to_owned(),
            loaded: false,
            installs: Vec::new(),
            install: 0,
            accounts: Vec::new(),
            source: None,
            targets: BTreeSet::new(),
            items: [true; Item::ACCOUNT.len()],
            by_character: false,
            characters: Vec::new(),
            character: None,
            character_targets: BTreeSet::new(),
            character_items: [true; Item::CHARACTER.len()],
            addons: Vec::new(),
            chosen_addons: BTreeSet::new(),
            disable_server_sync: true,
            clients_closed: false,
            sync_disabled: false,
            backups: Vec::new(),
            status: None,
        }
    }

    fn wtf(&self) -> Option<PathBuf> {
        self.installs.get(self.install).map(|i| i.wtf.clone())
    }

    fn load(&mut self) {
        self.loaded = true;
        self.installs = wtf::installs(&PathBuf::from(self.folder.trim()));
        self.install = 0;
        self.status = self.installs.is_empty().then(|| {
            (
                Tone::Warn,
                "No settings were found there. Choose the World of Warcraft folder, a game version folder such as _retail_, or its WTF folder, and log in once with each account.".into(),
            )
        });
        self.refresh();
    }

    /// Re-reads accounts, addons, backups, and the sync state of the chosen install.
    fn refresh(&mut self) {
        let wtf = self.wtf();
        self.accounts = wtf.as_deref().map(wtf::accounts).unwrap_or_default();
        if self
            .source
            .as_ref()
            .is_none_or(|source| !self.accounts.contains(source))
        {
            self.source = self.accounts.first().cloned();
            self.select_all_targets();
        }
        self.targets
            .retain(|t| self.accounts.contains(t) && Some(t) != self.source.as_ref());
        self.characters = wtf.as_deref().map(wtf::characters).unwrap_or_default();
        if self.chosen_character().is_none() {
            self.character = self
                .characters
                .iter()
                .max_by_key(|c| c.played)
                .map(Character::path);
            self.select_last_played();
        }
        let paths: Vec<_> = self.characters.iter().map(Character::path).collect();
        self.character_targets
            .retain(|t| paths.contains(t) && Some(t) != self.character.as_ref());
        self.addons = match (&wtf, self.source_path()) {
            (Some(wtf), Some(source)) => wtf::addons(wtf, &source),
            _ => Vec::new(),
        };
        self.chosen_addons.retain(|a| self.addons.contains(a));
        self.backups = wtf.as_deref().map(wtf::backups).unwrap_or_default();
        self.sync_disabled = wtf.as_deref().is_some_and(wtf::server_sync_disabled);
    }

    fn select_all_targets(&mut self) {
        self.targets = self
            .accounts
            .iter()
            .filter(|a| Some(*a) != self.source.as_ref())
            .cloned()
            .collect();
    }

    fn chosen_character(&self) -> Option<&Character> {
        let path = self.character.as_ref()?;
        self.characters.iter().find(|c| c.path() == *path)
    }

    /// Pre-selects the character each other account played last: most multiboxers keep the
    /// group logged in together, so those are the ones playing alongside the source.
    fn select_last_played(&mut self) {
        self.character_targets = match self.chosen_character() {
            Some(source) => wtf::last_played_elsewhere(&self.characters, source)
                .into_iter()
                .collect(),
            None => BTreeSet::new(),
        };
    }

    fn source_path(&self) -> Option<Vec<String>> {
        if self.by_character {
            self.character.clone()
        } else {
            self.source.clone().map(|account| vec![account])
        }
    }

    fn can_copy(&self) -> bool {
        if self.by_character {
            self.characters.len() > 1
        } else {
            self.accounts.len() > 1
        }
    }

    fn request(&self) -> Option<Request> {
        let (items, on): (&[Item], &[bool]) = if self.by_character {
            (&Item::CHARACTER, &self.character_items)
        } else {
            (&Item::ACCOUNT, &self.items)
        };
        let targets = if self.by_character {
            self.character_targets.iter().cloned().collect()
        } else {
            self.targets.iter().map(|t| vec![t.clone()]).collect()
        };
        Some(Request {
            source: self.source_path()?,
            targets,
            items: items
                .iter()
                .zip(on)
                .filter_map(|(item, on)| on.then_some(*item))
                .collect(),
            addons: self.chosen_addons.iter().cloned().collect(),
            disable_server_sync: self.disable_server_sync && !self.sync_disabled,
        })
    }

    /// Draws the tab. `running` counts listed and hidden WoW candidates. Returns a folder to save.
    pub fn ui(&mut self, ui: &mut egui::Ui, running: usize) -> Option<String> {
        if !self.loaded && !self.folder.trim().is_empty() {
            self.load();
        }
        let mut save = None;
        hint(
            ui,
            "Copy keybindings, macros, interface options, Edit Mode layouts, and addon settings from one account or character to others. Close every WoW client first: they rewrite these files when they exit.",
        );
        ui.add_space(4.);
        ui.label("World of Warcraft folder");
        let edit = ui.add(
            egui::TextEdit::singleline(&mut self.folder)
                .char_limit(1024)
                .hint_text("e.g. C:\\Program Files (x86)\\World of Warcraft")
                .desired_width(f32::INFINITY),
        );
        let entered = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        ui.horizontal_wrapped(|ui| {
            if ui.button("Load").clicked() || entered {
                self.load();
                save = Some(self.folder.trim().to_owned());
            }
            if ui
                .button("Find automatically")
                .on_hover_text("Checks the usual install locations")
                .clicked()
            {
                match wtf::find_folder() {
                    Some(folder) => {
                        self.folder = folder.display().to_string();
                        self.load();
                        save = Some(self.folder.clone());
                    }
                    None => {
                        self.status = Some((
                            Tone::Warn,
                            "The game was not found in the usual locations; enter its folder."
                                .into(),
                        ));
                    }
                }
            }
            if self.wtf().is_some() && ui.button("Rescan").clicked() {
                self.refresh();
            }
        });
        if self.installs.len() > 1 {
            ui.horizontal(|ui| {
                ui.label("Game version");
                let current = self.installs[self.install].name.clone();
                let mut chosen = self.install;
                egui::ComboBox::from_id_salt("sync_install")
                    .selected_text(current)
                    .show_ui(ui, |ui| {
                        for (i, install) in self.installs.iter().enumerate() {
                            ui.selectable_value(&mut chosen, i, &install.name);
                        }
                    });
                if chosen != self.install {
                    self.install = chosen;
                    self.source = None;
                    self.character = None;
                    self.refresh();
                }
            });
        }
        if self.wtf().is_some() {
            ui.add_space(4.);
            ui.horizontal(|ui| {
                let before = self.by_character;
                ui.selectable_value(&mut self.by_character, false, "Accounts");
                ui.selectable_value(&mut self.by_character, true, "Characters");
                if before != self.by_character {
                    self.chosen_addons.clear();
                    self.refresh();
                }
            });
            if self.by_character {
                self.character_ui(ui);
            } else {
                self.selection_ui(ui);
            }
            if self.can_copy() {
                ui.add_space(6.);
                self.copy_ui(ui, running);
            }
        }
        if let Some((tone, text)) = &self.status {
            ui.add_space(4.);
            theme::banner(ui, *tone, text, |_| {});
        }
        if self.wtf().is_some() {
            self.backups_ui(ui, running);
        }
        save
    }

    fn selection_ui(&mut self, ui: &mut egui::Ui) {
        if self.accounts.len() < 2 {
            hint(
                ui,
                "Two or more accounts are needed. Log in once with each account so the game creates its folder.",
            );
            return;
        }
        let mut source = self.source.clone();
        ui.horizontal(|ui| {
            ui.label("Copy from");
            egui::ComboBox::from_id_salt("sync_source")
                .selected_text(source.as_deref().unwrap_or("Choose an account"))
                .show_ui(ui, |ui| {
                    for account in &self.accounts {
                        ui.selectable_value(&mut source, Some(account.clone()), account);
                    }
                });
        });
        if source != self.source {
            self.source = source;
            self.select_all_targets();
            self.refresh();
        }
        ui.label("Copy to");
        ui.horizontal_wrapped(|ui| {
            for account in &self.accounts {
                if Some(account) == self.source.as_ref() {
                    continue;
                }
                let mut on = self.targets.contains(account);
                if ui.checkbox(&mut on, account).changed() {
                    if on {
                        self.targets.insert(account.clone());
                    } else {
                        self.targets.remove(account);
                    }
                }
            }
        });
        ui.add_space(4.);
        ui.label("Game settings");
        for (item, on) in Item::ACCOUNT.iter().zip(&mut self.items) {
            ui.checkbox(on, item.label(false))
                .on_hover_text(format!("Account/<account>/{}", item.file()));
        }
        ui.add_space(4.);
        self.addons_ui(ui);
    }

    fn character_ui(&mut self, ui: &mut egui::Ui) {
        if self.characters.len() < 2 {
            hint(
                ui,
                "Two or more characters are needed. Log in and out once with each character so the game creates its folder.",
            );
            return;
        }
        hint(
            ui,
            "The game names character folders after the character and realm only, so pick the pairs here. The character each other account played last is ticked for you, from when the game last saved its files.",
        );
        let label = |c: &Character| format!("{} · {}", c.label(), c.account);
        let mut source = self.character.clone();
        ui.horizontal(|ui| {
            ui.label("Copy from");
            egui::ComboBox::from_id_salt("sync_character")
                .selected_text(
                    self.chosen_character()
                        .map_or("Choose a character".into(), label),
                )
                .width(240.)
                .show_ui(ui, |ui| {
                    for character in &self.characters {
                        ui.selectable_value(&mut source, Some(character.path()), label(character))
                            .on_hover_text(played(character.played));
                    }
                });
        });
        if source != self.character {
            self.character = source;
            self.select_last_played();
            self.refresh();
        }
        ui.horizontal(|ui| {
            ui.label("Copy to");
            if ui.small_button("Last played on each account").clicked() {
                self.select_last_played();
            }
            if ui.small_button("None").clicked() {
                self.character_targets.clear();
            }
        });
        egui::ScrollArea::vertical()
            .id_salt("sync_character_targets")
            .max_height(160.)
            .min_scrolled_height(160.)
            .show(ui, |ui| {
                let mut account = None;
                for character in &self.characters {
                    let path = character.path();
                    if Some(&path) == self.character.as_ref() {
                        continue;
                    }
                    if account != Some(&character.account) {
                        account = Some(&character.account);
                        ui.label(
                            RichText::new(&character.account)
                                .small()
                                .color(theme::MUTED),
                        );
                    }
                    let mut on = self.character_targets.contains(&path);
                    let text = format!("{} · {}", character.label(), played(character.played));
                    if ui.checkbox(&mut on, text).changed() {
                        if on {
                            self.character_targets.insert(path);
                        } else {
                            self.character_targets.remove(&path);
                        }
                    }
                }
            });
        ui.add_space(4.);
        ui.label("Character settings");
        for (item, on) in Item::CHARACTER.iter().zip(&mut self.character_items) {
            ui.checkbox(on, item.label(true)).on_hover_text(format!(
                "Account/<account>/<realm>/<character>/{}",
                item.file()
            ));
        }
        ui.add_space(4.);
        self.addons_ui(ui);
    }

    fn addons_ui(&mut self, ui: &mut egui::Ui) {
        let title = format!(
            "Addon settings ({} of {})",
            self.chosen_addons.len(),
            self.addons.len()
        );
        egui::CollapsingHeader::new(title)
            .id_salt("sync_addons")
            .show(ui, |ui| {
                if self.addons.is_empty() {
                    hint(
                        ui,
                        if self.by_character {
                            "This character has no character-specific addon settings."
                        } else {
                            "This account has no account-wide addon settings."
                        },
                    );
                    return;
                }
                hint(
                    ui,
                    "Choose addons whose settings you want everywhere (e.g. WeakAuras, Plater, Details). Skip addons that record per-character data such as bags, alts, or auctions: copying replaces that data on the other accounts.",
                );
                ui.horizontal(|ui| {
                    if ui.small_button("All").clicked() {
                        self.chosen_addons = self.addons.iter().cloned().collect();
                    }
                    if ui.small_button("None").clicked() {
                        self.chosen_addons.clear();
                    }
                });
                egui::ScrollArea::vertical()
                    .id_salt("sync_addon_list")
                    .max_height(180.)
                    .min_scrolled_height(180.)
                    .show(ui, |ui| {
                        for addon in &self.addons {
                            let mut on = self.chosen_addons.contains(addon);
                            if ui.checkbox(&mut on, addon).changed() {
                                if on {
                                    self.chosen_addons.insert(addon.clone());
                                } else {
                                    self.chosen_addons.remove(addon);
                                }
                            }
                        }
                    });
            });
    }

    fn copy_ui(&mut self, ui: &mut egui::Ui, running: usize) {
        if self.sync_disabled {
            hint(
                ui,
                "Server sync of game settings is off for this game version, so copies are kept.",
            );
        } else {
            ui.checkbox(
                &mut self.disable_server_sync,
                "Keep copied settings instead of the server's copy",
            );
            hint(
                ui,
                "Blizzard's servers keep their own copy of these settings and can restore it at login. This sets synchronizeSettings, synchronizeConfig, synchronizeBindings, and synchronizeMacros to 0 in Config.wtf, which also stops syncing them between computers.",
            );
        }
        ui.checkbox(&mut self.clients_closed, "All WoW clients are closed");
        if running > 0 {
            let text = match running {
                1 => "A WoW client is still open. Exit it before copying.".to_owned(),
                n => format!("{n} WoW clients are still open. Exit them before copying."),
            };
            theme::banner(ui, Tone::Warn, &text, |_| {});
        }
        let wtf = self.wtf();
        let request = self.request();
        let planned = match (&wtf, &request) {
            (Some(wtf), Some(request)) => wtf::plan(wtf, request),
            _ => Err("Choose an account to copy from.".into()),
        };
        let ready = planned.is_ok() && self.clients_closed && running == 0;
        ui.horizontal_wrapped(|ui| {
            let clicked = ui
                .add_enabled(ready, theme::primary_button("Copy settings"))
                .clicked();
            match &planned {
                Ok(files) => hint(
                    ui,
                    &format!(
                        "{} file(s) to {} {}; replaced files are backed up first.",
                        files.len(),
                        request.as_ref().map_or(0, |r| r.targets.len()),
                        if self.by_character {
                            "character(s)"
                        } else {
                            "account(s)"
                        }
                    ),
                ),
                Err(error) => hint(ui, error),
            }
            if clicked && let (Some(wtf), Some(request)) = (&wtf, &request) {
                self.status = Some(match wtf::apply(wtf, request) {
                    Ok(outcome) => (
                        Tone::Info,
                        format!(
                            "Copied {} file(s). Restore the newest backup below to undo it. On each character's first login, pick the shared profile in addons that use profiles.",
                            outcome.files
                        ),
                    ),
                    Err(error) => (Tone::Error, error),
                });
                self.clients_closed = false;
                self.refresh();
            }
        });
    }

    fn backups_ui(&mut self, ui: &mut egui::Ui, running: usize) {
        let Some(wtf) = self.wtf() else { return };
        if self.backups.is_empty() {
            return;
        }
        ui.add_space(4.);
        let ready = self.clients_closed && running == 0;
        let mut action = None;
        egui::CollapsingHeader::new(format!("Backups ({})", self.backups.len()))
            .id_salt("sync_backups")
            .show(ui, |ui| {
                hint(
                    ui,
                    &format!(
                        "Stored in {}. Restoring puts back the replaced files and removes the ones a copy added.",
                        wtf.join(wtf::BACKUP_DIR).display()
                    ),
                );
                for backup in &self.backups {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(format!("{} · {} file(s)", backup.label, backup.files));
                        if ui
                            .add_enabled(ready, egui::Button::new("Restore"))
                            .on_disabled_hover_text(
                                "Close all WoW clients and confirm it above first",
                            )
                            .clicked()
                        {
                            action = Some((true, backup.name.clone()));
                        }
                        if ui.button("Delete").clicked() {
                            action = Some((false, backup.name.clone()));
                        }
                    });
                }
            });
        if let Some((restore, name)) = action {
            self.status = Some(if restore {
                match wtf::restore(&wtf, &name) {
                    Ok(n) => (Tone::Info, format!("Restored {n} file(s).")),
                    Err(error) => (Tone::Error, error),
                }
            } else {
                match wtf::delete_backup(&wtf, &name) {
                    Ok(()) => (Tone::Info, "Deleted the backup.".into()),
                    Err(error) => (Tone::Error, error),
                }
            });
            self.refresh();
        }
    }
}

fn played(time: Option<SystemTime>) -> String {
    let Some(secs) = time
        .and_then(|time| SystemTime::now().duration_since(time).ok())
        .map(|age| age.as_secs())
    else {
        return "never played".into();
    };
    match secs {
        0..3600 => "played within the hour".into(),
        3600..86_400 => format!("played {}h ago", secs / 3600),
        _ => format!("played {}d ago", secs / 86_400),
    }
}
