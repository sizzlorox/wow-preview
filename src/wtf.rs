//! Copies World of Warcraft account settings (the `WTF` folder) between accounts of one install.
//!
//! Only files the user selects are touched, and only on request from the panel. Every file that
//! is replaced or created is recorded in a backup under `WTF/wow-preview-backups/` first, so a
//! copy can be undone. The game must be closed: clients rewrite these files when they log out.

use atomicwrites::{AllowOverwrite, AtomicFile};
use std::{
    fs::{self, File},
    io::{self, Write},
    path::{Component, Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

pub const BACKUP_DIR: &str = "wow-preview-backups";
const CREATED_LIST: &str = "created.txt";
const CONFIG: &str = "Config.wtf";
/// Console variables that let Blizzard's servers replace the local settings files at login.
pub const SYNC_CVARS: [&str; 4] = [
    "synchronizeSettings",
    "synchronizeConfig",
    "synchronizeBindings",
    "synchronizeMacros",
];

/// Settings files kept in `WTF/Account/<account>/` or `WTF/Account/<account>/<realm>/<character>/`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Item {
    Keybindings,
    Macros,
    Interface,
    EditMode,
    CharacterEditMode,
    Layout,
    Chat,
    ClickBindings,
    EnabledAddons,
}

impl Item {
    pub const ACCOUNT: [Item; 4] = [
        Item::Keybindings,
        Item::Macros,
        Item::Interface,
        Item::EditMode,
    ];
    pub const CHARACTER: [Item; 8] = [
        Item::Keybindings,
        Item::Macros,
        Item::Interface,
        Item::CharacterEditMode,
        Item::Layout,
        Item::Chat,
        Item::ClickBindings,
        Item::EnabledAddons,
    ];

    pub fn file(self) -> &'static str {
        match self {
            Item::Keybindings => "bindings-cache.wtf",
            Item::Macros => "macros-cache.txt",
            Item::Interface => "config-cache.wtf",
            Item::EditMode => "edit-mode-cache-account.txt",
            Item::CharacterEditMode => "edit-mode-cache-character.txt",
            Item::Layout => "layout-local.txt",
            Item::Chat => "chat-cache.txt",
            Item::ClickBindings => "click-bindings-cache.txt",
            Item::EnabledAddons => "AddOns.txt",
        }
    }

    pub fn label(self, character: bool) -> &'static str {
        match (self, character) {
            (Item::Keybindings, false) => "Keybindings",
            (Item::Keybindings, true) => "Character-specific keybindings",
            (Item::Macros, false) => "Account-wide macros",
            (Item::Macros, true) => "Character-specific macros",
            (Item::Interface, false) => "Interface options",
            (Item::Interface, true) => "Character options",
            (Item::EditMode, _) => "Edit Mode layouts",
            (Item::CharacterEditMode, _) => "Active Edit Mode layout",
            (Item::Layout, _) => "Moved frame positions",
            (Item::Chat, _) => "Chat windows and channels",
            (Item::ClickBindings, _) => "Click bindings",
            (Item::EnabledAddons, _) => "Enabled addons",
        }
    }
}

/// One game version's settings folder, e.g. `_retail_/WTF`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Install {
    pub wtf: PathBuf,
    pub name: String,
}

/// A character folder, `Account/<account>/<realm>/<name>`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Character {
    pub account: String,
    pub realm: String,
    pub name: String,
    /// When the game last wrote one of its files, i.e. roughly its last logout.
    pub played: Option<SystemTime>,
}

impl Character {
    pub fn path(&self) -> Vec<String> {
        vec![self.account.clone(), self.realm.clone(), self.name.clone()]
    }

    pub fn label(&self) -> String {
        format!("{} - {}", self.name, self.realm)
    }
}

/// `source` and each target are folders under `Account/`: `[account]` or `[account, realm, name]`.
pub struct Request {
    pub source: Vec<String>,
    pub targets: Vec<Vec<String>>,
    pub items: Vec<Item>,
    /// SavedVariables file names without `.lua`.
    pub addons: Vec<String>,
    pub disable_server_sync: bool,
}

pub struct Outcome {
    pub files: usize,
}

pub struct Backup {
    pub name: String,
    pub label: String,
    pub files: usize,
}

/// The settings folders under `folder`, which may be the game folder, a game version folder
/// such as `_retail_`, or a `WTF` folder.
pub fn installs(folder: &Path) -> Vec<Install> {
    let is_wtf = |wtf: &Path| wtf.join("Account").is_dir();
    let install = |wtf: PathBuf| {
        let name = wtf
            .parent()
            .and_then(Path::file_name)
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "WTF".into());
        Install { wtf, name }
    };
    if folder.as_os_str().is_empty() {
        return Vec::new();
    }
    if is_wtf(folder) {
        return vec![install(folder.to_owned())];
    }
    if is_wtf(&folder.join("WTF")) {
        return vec![install(folder.join("WTF"))];
    }
    let mut found: Vec<_> = fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path().join("WTF"))
        .filter(|wtf| is_wtf(wtf))
        .map(install)
        .collect();
    found.sort_by_key(|install| (install.name != "_retail_", install.name.to_lowercase()));
    found
}

/// Common install locations, checked only when the user asks to find the game.
fn candidate_folders() -> Vec<PathBuf> {
    let mut list = Vec::new();
    if cfg!(windows) {
        for drive in ['C', 'D', 'E', 'F', 'G'] {
            for sub in [
                r"Program Files (x86)\World of Warcraft",
                r"Program Files\World of Warcraft",
                r"World of Warcraft",
                r"Games\World of Warcraft",
                r"Battle.net\World of Warcraft",
            ] {
                list.push(PathBuf::from(format!(r"{drive}:\{sub}")));
            }
        }
    }
    if cfg!(target_os = "macos") {
        list.push("/Applications/World of Warcraft".into());
    }
    if let Some(dirs) = directories::BaseDirs::new() {
        let home = dirs.home_dir();
        if cfg!(target_os = "macos") {
            list.push(home.join("Applications/World of Warcraft"));
        }
        if cfg!(target_os = "linux") {
            for prefix in ["Games/battlenet", "Games/battle-net", ".wine"] {
                list.push(
                    home.join(prefix)
                        .join("drive_c/Program Files (x86)/World of Warcraft"),
                );
            }
        }
    }
    list
}

pub fn find_folder() -> Option<PathBuf> {
    candidate_folders()
        .into_iter()
        .find(|folder| !installs(folder).is_empty())
}

/// A single file or folder name, never a path that could leave the settings folder.
fn component(name: &str) -> Result<&str, String> {
    let valid = !name.is_empty()
        && name != "."
        && name != ".."
        && !name.chars().any(|c| c.is_control() || "/\\:".contains(c));
    if valid {
        Ok(name)
    } else {
        Err(format!("“{name}” is not a valid name."))
    }
}

fn names(dir: &Path, keep: impl Fn(&fs::DirEntry, &str) -> Option<String>) -> Vec<String> {
    let mut list: Vec<_> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            component(&name).ok()?;
            keep(&entry, &name)
        })
        .collect();
    list.sort_by_key(|name| name.to_lowercase());
    list
}

/// Account folders, e.g. `12345678#1`. Each needs one login before it exists.
pub fn accounts(wtf: &Path) -> Vec<String> {
    names(&wtf.join("Account"), |entry, name| {
        (entry.path().is_dir() && !name.starts_with('.') && name != "SavedVariables")
            .then(|| name.to_owned())
    })
}

/// Characters of every account, sorted by account, realm, and name.
pub fn characters(wtf: &Path) -> Vec<Character> {
    let dirs = |dir: &Path| {
        names(dir, |entry, name| {
            (entry.path().is_dir() && !name.starts_with('.') && name != "SavedVariables")
                .then(|| name.to_owned())
        })
    };
    let mut list = Vec::new();
    for account in accounts(wtf) {
        let account_dir = wtf.join("Account").join(&account);
        for realm in dirs(&account_dir) {
            for name in dirs(&account_dir.join(&realm)) {
                let played = newest_in(&account_dir.join(&realm).join(&name));
                list.push(Character {
                    account: account.clone(),
                    realm: realm.clone(),
                    name,
                    played,
                });
            }
        }
    }
    list
}

/// The most recently played character of each account other than `source`'s.
pub fn last_played_elsewhere(characters: &[Character], source: &Character) -> Vec<Vec<String>> {
    let mut latest: Vec<&Character> = Vec::new();
    for character in characters.iter().filter(|c| c.account != source.account) {
        match latest.iter_mut().find(|c| c.account == character.account) {
            Some(best) if character.played > best.played => *best = character,
            Some(_) => {}
            None => latest.push(character),
        }
    }
    latest.into_iter().map(Character::path).collect()
}

/// `Account/<parts…>`, accepting an account or an account, realm, and character.
fn folder(parts: &[String]) -> Result<PathBuf, String> {
    if !matches!(parts.len(), 1 | 3) {
        return Err("Choose an account or a character.".into());
    }
    let mut path = PathBuf::from("Account");
    for part in parts {
        path.push(component(part)?);
    }
    Ok(path)
}

fn describe(parts: &[String]) -> String {
    match parts {
        [account, realm, name] => format!("{name} - {realm} ({account})"),
        _ => format!("Account {}", parts.join("/")),
    }
}

/// Addon settings files of an account or character folder, without `.lua`.
pub fn addons(wtf: &Path, parts: &[String]) -> Vec<String> {
    let Ok(dir) = folder(parts) else {
        return Vec::new();
    };
    names(&wtf.join(dir).join("SavedVariables"), |entry, name| {
        let addon = name.strip_suffix(".lua")?;
        (entry.path().is_file() && !addon.is_empty()).then(|| addon.to_owned())
    })
}

/// Source files and their destinations relative to the `WTF` folder.
pub fn plan(wtf: &Path, request: &Request) -> Result<Vec<(PathBuf, PathBuf)>, String> {
    let source = folder(&request.source)?;
    let source_dir = wtf.join(&source);
    if !source_dir.is_dir() {
        return Err(format!("{} was not found.", describe(&request.source)));
    }
    let mut files = Vec::new();
    for item in &request.items {
        let from = source_dir.join(item.file());
        if fs::metadata(&from).is_ok_and(|meta| meta.is_file() && meta.len() > 0) {
            files.push((from, PathBuf::from(item.file())));
        }
    }
    for addon in &request.addons {
        let file = format!("{}.lua", component(addon)?);
        let from = source_dir.join("SavedVariables").join(&file);
        if from.is_file() {
            files.push((from, Path::new("SavedVariables").join(file)));
        }
    }
    let mut copies = Vec::new();
    for parts in &request.targets {
        let target = folder(parts)?;
        if parts.len() != request.source.len() {
            return Err("Copy between accounts or between characters, not both.".into());
        }
        if target == source {
            continue;
        }
        if !wtf.join(&target).is_dir() {
            return Err(format!("{} was not found.", describe(parts)));
        }
        for (from, rel) in &files {
            copies.push((from.clone(), target.join(rel)));
        }
    }
    if copies.is_empty() {
        return Err("Nothing to copy: choose targets and at least one setting.".into());
    }
    Ok(copies)
}

fn context(path: &Path) -> impl Fn(io::Error) -> String + '_ {
    move |err| format!("{}: {err}", path.display())
}

fn modified(path: &Path) -> Option<SystemTime> {
    fs::metadata(path).and_then(|meta| meta.modified()).ok()
}

/// The newest file time in `dir`, ignoring subfolders.
fn newest_in(dir: &Path) -> Option<SystemTime> {
    fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| entry.metadata().ok())
        .filter(|meta| meta.is_file())
        .filter_map(|meta| meta.modified().ok())
        .max()
}

/// Writes `to` atomically, stamped with `time` so a copy does not look like a recent login.
fn copy_atomic(from: &Path, to: &Path, time: Option<SystemTime>) -> Result<(), String> {
    if let Some(parent) = to.parent() {
        fs::create_dir_all(parent).map_err(context(parent))?;
    }
    AtomicFile::new(to, AllowOverwrite)
        .write(|file| {
            io::copy(&mut File::open(from)?, file)?;
            match time {
                Some(time) => file.set_modified(time),
                None => Ok(()),
            }
        })
        .map_err(|err| format!("{}: {err}", to.display()))
}

/// Copies the planned files after backing up everything they replace or create.
pub fn apply(wtf: &Path, request: &Request) -> Result<Outcome, String> {
    let copies = plan(wtf, request)?;
    let mut touched: Vec<PathBuf> = copies.iter().map(|(_, rel)| rel.clone()).collect();
    if request.disable_server_sync {
        touched.push(CONFIG.into());
    }
    let backup = new_backup(wtf)?;
    let mut created = String::new();
    for rel in &touched {
        let current = wtf.join(rel);
        if current.exists() {
            let saved = backup.join(rel);
            fs::create_dir_all(saved.parent().unwrap_or(&backup)).map_err(context(&backup))?;
            fs::copy(&current, &saved).map_err(context(&current))?;
            if let Some(time) = modified(&current) {
                let _ = File::options()
                    .write(true)
                    .open(&saved)
                    .and_then(|file| file.set_modified(time));
            }
        } else {
            let parts: Vec<_> = rel.iter().map(|part| part.to_string_lossy()).collect();
            created.push_str(&parts.join("/"));
            created.push('\n');
        }
    }
    let list = backup.join(CREATED_LIST);
    fs::write(&list, created).map_err(context(&list))?;
    let failed =
        |error: String| format!("{error} Restore the newest backup to undo partial changes.");
    for (from, rel) in &copies {
        let to = wtf.join(rel);
        let time = modified(&to).or_else(|| to.parent().and_then(newest_in));
        copy_atomic(from, &to, time).map_err(failed)?;
    }
    if request.disable_server_sync {
        disable_server_sync(&wtf.join(CONFIG)).map_err(failed)?;
    }
    Ok(Outcome {
        files: copies.len(),
    })
}

fn new_backup(wtf: &Path) -> Result<PathBuf, String> {
    let root = wtf.join(BACKUP_DIR);
    fs::create_dir_all(&root).map_err(context(&root))?;
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |time| time.as_secs());
    for n in 0.. {
        let name = if n == 0 {
            secs.to_string()
        } else {
            format!("{secs}-{n}")
        };
        let dir = root.join(&name);
        match fs::create_dir(&dir) {
            Ok(()) => return Ok(dir),
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(context(&dir)(err)),
        }
    }
    unreachable!()
}

fn files_under(dir: &Path, out: &mut Vec<PathBuf>) -> io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        if path.is_dir() {
            files_under(&path, out)?;
        } else {
            out.push(path);
        }
    }
    Ok(())
}

/// Backups, newest first.
pub fn backups(wtf: &Path) -> Vec<Backup> {
    let root = wtf.join(BACKUP_DIR);
    let mut list: Vec<_> = names(&root, |entry, name| {
        entry.path().is_dir().then(|| name.into())
    })
    .into_iter()
    .map(|name| {
        let dir = root.join(&name);
        let mut saved = Vec::new();
        let _ = files_under(&dir, &mut saved);
        let created = fs::read_to_string(dir.join(CREATED_LIST))
            .map_or(0, |list| list.lines().filter(|l| !l.is_empty()).count());
        let secs = name.split('-').next().and_then(|s| s.parse().ok());
        Backup {
            label: secs.map_or_else(|| name.clone(), utc_label),
            files: saved.len().saturating_sub(1) + created,
            name,
        }
    })
    .collect();
    list.sort_by_key(|backup| {
        let (secs, n) = backup.name.split_once('-').unwrap_or((&backup.name, "0"));
        std::cmp::Reverse((secs.parse::<u64>().ok(), n.parse::<u32>().ok()))
    });
    list
}

/// Puts back every file a copy replaced and removes the files it created.
pub fn restore(wtf: &Path, name: &str) -> Result<usize, String> {
    let dir = wtf.join(BACKUP_DIR).join(component(name)?);
    let list = dir.join(CREATED_LIST);
    let created = fs::read_to_string(&list).map_err(context(&list))?;
    let mut saved = Vec::new();
    files_under(&dir, &mut saved).map_err(context(&dir))?;
    let mut count = 0;
    for file in saved.iter().filter(|file| **file != list) {
        let rel = file.strip_prefix(&dir).map_err(|err| err.to_string())?;
        copy_atomic(file, &wtf.join(rel), modified(file))?;
        count += 1;
    }
    for line in created.lines().filter(|line| !line.is_empty()) {
        let rel = Path::new(line);
        if !rel
            .components()
            .all(|part| matches!(part, Component::Normal(_)))
        {
            return Err(format!("Backup {name} lists an invalid path."));
        }
        let path = wtf.join(rel);
        match fs::remove_file(&path) {
            Ok(()) => count += 1,
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            Err(err) => return Err(context(&path)(err)),
        }
    }
    Ok(count)
}

pub fn delete_backup(wtf: &Path, name: &str) -> Result<(), String> {
    let dir = wtf.join(BACKUP_DIR).join(component(name)?);
    fs::remove_dir_all(&dir).map_err(context(&dir))
}

/// `SET name "value"` lines of a `.wtf` file.
fn cvar(line: &str) -> Option<(&str, &str)> {
    let (name, value) = line.trim().strip_prefix("SET ")?.trim().split_once(' ')?;
    Some((name, value.trim().trim_matches('"')))
}

pub fn server_sync_disabled(wtf: &Path) -> bool {
    let text = fs::read_to_string(wtf.join(CONFIG)).unwrap_or_default();
    SYNC_CVARS.iter().all(|wanted| {
        text.lines()
            .filter_map(cvar)
            .any(|(name, value)| name.eq_ignore_ascii_case(wanted) && value == "0")
    })
}

fn disable_server_sync(config: &Path) -> Result<(), String> {
    let text = match fs::read_to_string(config) {
        Ok(text) => text,
        Err(err) if err.kind() == io::ErrorKind::NotFound => String::new(),
        Err(err) => return Err(context(config)(err)),
    };
    let newline = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let mut lines: Vec<String> = text
        .lines()
        .filter(|line| {
            cvar(line).is_none_or(|(name, _)| {
                !SYNC_CVARS
                    .iter()
                    .any(|cvar| name.eq_ignore_ascii_case(cvar))
            })
        })
        .map(str::to_owned)
        .collect();
    lines.extend(SYNC_CVARS.iter().map(|name| format!("SET {name} \"0\"")));
    let mut bytes = lines.join(newline);
    bytes.push_str(newline);
    AtomicFile::new(config, AllowOverwrite)
        .write(|file| file.write_all(bytes.as_bytes()))
        .map_err(|err| format!("{}: {err}", config.display()))
}

/// `YYYY-MM-DD HH:MM UTC` without a date library (civil-from-days, proleptic Gregorian).
fn utc_label(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    let (hour, minute) = (secs % 86_400 / 3600, secs % 3600 / 60);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02} {hour:02}:{minute:02} UTC")
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Temp(PathBuf);

    impl Temp {
        fn new(name: &str) -> Self {
            let dir =
                std::env::temp_dir().join(format!("wow-preview-wtf-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn write(path: &Path, text: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn read(path: &Path) -> Option<String> {
        fs::read_to_string(path).ok()
    }

    #[test]
    fn finds_settings_folders_from_any_level() {
        let temp = Temp::new("find");
        let root = &temp.0;
        fs::create_dir_all(root.join("_retail_/WTF/Account/1#1")).unwrap();
        fs::create_dir_all(root.join("_classic_/WTF/Account/1#1")).unwrap();
        fs::create_dir_all(root.join("_retail_/WTF/Account/SavedVariables")).unwrap();
        let names: Vec<_> = installs(root).into_iter().map(|i| i.name).collect();
        assert_eq!(names, ["_retail_", "_classic_"]);
        let retail = root.join("_retail_");
        assert_eq!(installs(&retail)[0].wtf, retail.join("WTF"));
        assert_eq!(installs(&retail.join("WTF"))[0].name, "_retail_");
        assert_eq!(accounts(&retail.join("WTF")), ["1#1"]);
        assert!(installs(&root.join("missing")).is_empty());
    }

    #[test]
    fn copies_selected_settings_and_restores_them() {
        let temp = Temp::new("copy");
        let wtf = temp.0.join("WTF");
        let (main, alt) = (wtf.join("Account/1#1"), wtf.join("Account/1#2"));
        write(
            &wtf.join(CONFIG),
            "SET portal \"US\"\r\nSET synchronizeConfig \"1\"\r\n",
        );
        write(&main.join("bindings-cache.wtf"), "main binds");
        write(&main.join("macros-cache.txt"), "main macros");
        write(&main.join("config-cache.wtf"), "");
        write(&main.join("SavedVariables/WeakAuras.lua"), "auras");
        write(&main.join("SavedVariables/Bagnon.lua"), "bags");
        write(&alt.join("bindings-cache.wtf"), "alt binds");
        write(&alt.join("SavedVariables/Bagnon.lua"), "alt bags");
        assert_eq!(addons(&wtf, &["1#1".into()]), ["Bagnon", "WeakAuras"]);
        assert_eq!(accounts(&wtf), ["1#1", "1#2"]);

        let request = Request {
            source: vec!["1#1".into()],
            targets: vec![vec!["1#1".into()], vec!["1#2".into()]],
            items: Item::ACCOUNT.to_vec(),
            addons: vec!["WeakAuras".into(), "Missing".into()],
            disable_server_sync: true,
        };
        let outcome = apply(&wtf, &request).unwrap();
        // Empty and missing source files are skipped; the source account is never a target.
        assert_eq!(outcome.files, 3);
        assert_eq!(read(&alt.join("bindings-cache.wtf")).unwrap(), "main binds");
        assert_eq!(read(&alt.join("macros-cache.txt")).unwrap(), "main macros");
        assert_eq!(
            read(&alt.join("SavedVariables/WeakAuras.lua")).unwrap(),
            "auras"
        );
        assert_eq!(
            read(&alt.join("SavedVariables/Bagnon.lua")).unwrap(),
            "alt bags"
        );
        assert!(!alt.join("config-cache.wtf").exists());
        let config = read(&wtf.join(CONFIG)).unwrap();
        assert!(config.starts_with("SET portal \"US\"\r\n"));
        assert_eq!(config.matches("synchronizeConfig").count(), 1);
        assert!(server_sync_disabled(&wtf));

        let list = backups(&wtf);
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].files, 4);
        assert_eq!(restore(&wtf, &list[0].name).unwrap(), 4);
        assert_eq!(read(&alt.join("bindings-cache.wtf")).unwrap(), "alt binds");
        assert!(!alt.join("macros-cache.txt").exists());
        assert!(!alt.join("SavedVariables/WeakAuras.lua").exists());
        assert!(!server_sync_disabled(&wtf));
        delete_backup(&wtf, &list[0].name).unwrap();
        assert!(backups(&wtf).is_empty());
    }

    #[test]
    fn rejects_names_that_leave_the_settings_folder() {
        let temp = Temp::new("names");
        let wtf = temp.0.join("WTF");
        fs::create_dir_all(wtf.join("Account/1#1")).unwrap();
        let mut request = Request {
            source: vec!["1#1".into()],
            targets: vec![vec!["../outside".into()]],
            items: vec![Item::Keybindings],
            addons: Vec::new(),
            disable_server_sync: false,
        };
        assert!(plan(&wtf, &request).is_err());
        request.targets = vec![vec!["1#1".into()]];
        assert!(plan(&wtf, &request).is_err(), "nothing to copy");
        request.targets = vec![vec!["1#1".into(), "..".into(), "x".into()]];
        assert!(plan(&wtf, &request).is_err());
        request.source = vec!["..".into()];
        assert!(plan(&wtf, &request).is_err());
        assert!(restore(&wtf, "../x").is_err());
    }

    #[test]
    fn copies_between_characters_and_suggests_last_played() {
        let temp = Temp::new("chars");
        let wtf = temp.0.join("WTF");
        let main = wtf.join("Account/1#1/Realm/Main");
        let (old, recent) = (
            wtf.join("Account/1#2/Realm/Old"),
            wtf.join("Account/1#2/Other/Recent"),
        );
        write(&main.join("AddOns.txt"), "WeakAuras: enabled");
        write(&main.join("layout-local.txt"), "frames");
        write(&main.join("SavedVariables/Plater.lua"), "plates");
        write(&old.join("AddOns.txt"), "old");
        std::thread::sleep(std::time::Duration::from_millis(20));
        write(&recent.join("AddOns.txt"), "recent");
        fs::create_dir_all(wtf.join("Account/1#1/SavedVariables")).unwrap();

        let list = characters(&wtf);
        let labels: Vec<_> = list
            .iter()
            .map(|c| (c.account.as_str(), c.label()))
            .collect();
        assert_eq!(
            labels,
            [
                ("1#1", "Main - Realm".into()),
                ("1#2", "Recent - Other".into()),
                ("1#2", "Old - Realm".into()),
            ]
        );
        let targets = last_played_elsewhere(&list, &list[0]);
        assert_eq!(targets, [list[1].path()]);
        assert_eq!(addons(&wtf, &list[0].path()), ["Plater"]);

        let request = Request {
            source: list[0].path(),
            targets,
            items: Item::CHARACTER.to_vec(),
            addons: vec!["Plater".into()],
            disable_server_sync: false,
        };
        assert_eq!(apply(&wtf, &request).unwrap().files, 3);
        assert_eq!(
            characters(&wtf)[1].played,
            list[1].played,
            "copies keep file times"
        );
        assert_eq!(
            read(&recent.join("AddOns.txt")).unwrap(),
            "WeakAuras: enabled"
        );
        assert_eq!(read(&recent.join("layout-local.txt")).unwrap(), "frames");
        assert_eq!(
            read(&recent.join("SavedVariables/Plater.lua")).unwrap(),
            "plates"
        );
        assert_eq!(read(&old.join("AddOns.txt")).unwrap(), "old");
        let mixed = Request {
            targets: vec![vec!["1#2".into()]],
            ..request
        };
        assert!(plan(&wtf, &mixed).is_err());
    }

    #[test]
    fn labels_backups_in_utc() {
        assert_eq!(utc_label(0), "1970-01-01 00:00 UTC");
        assert_eq!(utc_label(1_796_528_000), "2026-12-06 03:33 UTC");
    }
}
