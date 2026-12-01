//! The user's projects: the folders they work in, each with a name, a colour and an icon they
//! chose. Kept in `%APPDATA%/po/projects.json`. The folders where sessions were saved show too,
//! unless they are Po's own (Po Labs, a trial's sandbox, a temporary folder).

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Project {
    pub path: String,
    /// What the user calls it; the folder's name until they rename it.
    pub name: String,
    /// One of the app's colours, by name ("moss", "sky"…); `None`: the app chooses.
    pub color: Option<String>,
    /// One of the app's icons, by name; `None`: the first letter.
    pub icon: Option<String>,
    /// When it was added, RFC 3339.
    pub added: String,
    /// Taken off the list by the user: its sessions stay, the folder no longer shows.
    pub hidden: bool,
}

fn file() -> Option<PathBuf> {
    let base = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
    Some(base.join("po").join("projects.json"))
}

pub fn load() -> Vec<Project> {
    file().and_then(|f| std::fs::read_to_string(f).ok()).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

fn save(projects: &[Project]) -> Result<(), String> {
    let file = file().ok_or_else(|| "no settings folder".to_owned())?;
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let text = serde_json::to_string_pretty(projects).map_err(|e| e.to_string())?;
    // Written aside then moved: a crash halfway never leaves half a list.
    let tmp = file.with_extension("json.tmp");
    std::fs::write(&tmp, text).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, &file).map_err(|e| e.to_string())
}

/// Two spellings of one folder (Windows: case and separators do not matter).
pub fn same(a: &str, b: &str) -> bool {
    crate::service::same_folder(a, b)
}

/// A folder of Po's own, never shown as a project: Po Labs and its trials, Po's settings, a
/// temporary folder, an agent's scratch space.
pub fn technical(path: &str) -> bool {
    let p = path.replace('\\', "/").to_lowercase();
    let under = |dir: Option<std::ffi::OsString>| {
        dir.map(|d| d.to_string_lossy().replace('\\', "/").to_lowercase().trim_end_matches('/').to_owned())
            .is_some_and(|d| !d.is_empty() && (p == d || p.starts_with(&format!("{d}/"))))
    };
    under(std::env::var_os("TEMP"))
        || under(std::env::var_os("TMP"))
        || under(std::env::var_os("APPDATA").map(|a| PathBuf::from(a).join("po").into_os_string()))
        || p.contains("/po/labs/")
        || p.contains("/.claude/jobs/")
        || p.starts_with("/tmp/")
}

fn now() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

fn folder_name(path: &str) -> String {
    Path::new(path).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| path.to_owned())
}

/// Adds the folder at `path` to the projects. `create`: the folder is made (with `.po/` in it,
/// and a git repository if `git`); else it must exist. A project taken off the list before comes
/// back.
pub fn add(path: &str, name: Option<&str>, create: bool, git: bool) -> Result<Project, String> {
    let path = path.trim().trim_end_matches(['\\', '/']).to_owned();
    if path.is_empty() {
        return Err(po_i18n::t!("projects.no_path").to_owned());
    }
    let dir = Path::new(&path);
    if create {
        std::fs::create_dir_all(dir.join(".po")).map_err(|e| po_i18n::t!("projects.cannot_create", path = path, err = e))?;
        if git && !dir.join(".git").exists() {
            let status = std::process::Command::new("git").arg("init").arg("--quiet").current_dir(dir).status();
            if !status.is_ok_and(|s| s.success()) {
                return Err(po_i18n::t!("projects.git_failed").to_owned());
            }
        }
    } else if !dir.is_dir() {
        return Err(po_i18n::t!("projects.not_a_folder", path = path));
    }
    let mut list = load();
    let project = match list.iter_mut().find(|p| same(&p.path, &path)) {
        Some(existing) => {
            existing.hidden = false;
            if let Some(name) = name.map(str::trim).filter(|n| !n.is_empty()) {
                existing.name = name.to_owned();
            }
            existing.clone()
        }
        None => {
            let project = Project {
                name: name.map(str::trim).filter(|n| !n.is_empty()).map(str::to_owned).unwrap_or_else(|| folder_name(&path)),
                path: path.clone(),
                added: now(),
                ..Default::default()
            };
            list.push(project.clone());
            project
        }
    };
    save(&list)?;
    Ok(project)
}

/// Changes what the user set on a project; a folder only seen through its sessions joins the list.
pub fn edit(path: &str, name: Option<&str>, color: Option<&str>, icon: Option<&str>) -> Result<Project, String> {
    let mut list = load();
    let at = match list.iter().position(|p| same(&p.path, path)) {
        Some(at) => at,
        None => {
            list.push(Project { path: path.to_owned(), name: folder_name(path), added: now(), ..Default::default() });
            list.len() - 1
        }
    };
    let project = &mut list[at];
    if let Some(name) = name.map(str::trim).filter(|n| !n.is_empty()) {
        project.name = name.to_owned();
    }
    // An empty value gives the choice back to the app.
    if let Some(color) = color {
        project.color = Some(color.to_owned()).filter(|c| !c.is_empty());
    }
    if let Some(icon) = icon {
        project.icon = Some(icon.to_owned()).filter(|i| !i.is_empty());
    }
    let project = project.clone();
    save(&list)?;
    Ok(project)
}

/// Takes a project off the list: its folder and sessions stay as they are.
pub fn remove(path: &str) -> Result<(), String> {
    let mut list = load();
    match list.iter_mut().find(|p| same(&p.path, path)) {
        Some(p) => p.hidden = true,
        None => list.push(Project { path: path.to_owned(), name: folder_name(path), added: now(), hidden: true, ..Default::default() }),
    }
    save(&list)
}

/// A place in the PC's folders, for the phone's folder picker.
pub use po_wire::PlaceInfo as Place;

/// The folders in `path`, by name; without a path, where to start: the user's folders and the
/// drives. Hidden and system folders are left out.
pub fn browse(path: Option<&str>) -> Result<Vec<Place>, String> {
    let Some(path) = path.map(str::trim).filter(|p| !p.is_empty()) else { return Ok(starts()) };
    let entries = std::fs::read_dir(path).map_err(|e| po_i18n::t!("projects.cannot_read", path = path, err = e))?;
    let mut places: Vec<Place> = entries
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            (!name.starts_with('.') && !name.starts_with('$') && !hidden(&e.path())).then(|| Place { name, path: e.path().display().to_string() })
        })
        .collect();
    places.sort_by_key(|p| p.name.to_lowercase());
    Ok(places)
}

#[cfg(windows)]
fn hidden(path: &Path) -> bool {
    use std::os::windows::fs::MetadataExt;
    // FILE_ATTRIBUTE_HIDDEN | FILE_ATTRIBUTE_SYSTEM
    std::fs::metadata(path).is_ok_and(|m| m.file_attributes() & 0x6 != 0)
}

#[cfg(not(windows))]
fn hidden(_: &Path) -> bool {
    false
}

fn starts() -> Vec<Place> {
    let mut places = Vec::new();
    if let Some(home) = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")).map(PathBuf::from) {
        for sub in ["Documents", "Desktop", "Downloads"] {
            let dir = home.join(sub);
            if dir.is_dir() {
                places.push(Place { name: sub.to_owned(), path: dir.display().to_string() });
            }
        }
        places.push(Place { name: folder_name(&home.display().to_string()), path: home.display().to_string() });
    }
    if cfg!(windows) {
        for letter in b'A'..=b'Z' {
            let root = format!("{}:\\", letter as char);
            if Path::new(&root).is_dir() {
                places.push(Place { name: format!("{}:", letter as char), path: root });
            }
        }
    } else {
        places.push(Place { name: "/".into(), path: "/".into() });
    }
    places
}

/// Connects a network share (`\\server\share`) with a user and a password, for this session of
/// Windows; `remember`: Windows keeps the password (its credential manager) and connects again
/// by itself. Without a password, only checks that the share answers.
pub fn connect_share(path: &str, user: Option<&str>, password: Option<&str>, remember: bool) -> Result<(), String> {
    let path = path.trim().trim_end_matches(['\\', '/']);
    if !path.starts_with("\\\\") {
        return Err(po_i18n::t!("projects.not_a_share", path = path));
    }
    if cfg!(not(windows)) {
        return Err(po_i18n::t!("projects.share_windows_only").to_owned());
    }
    if let (Some(user), Some(password)) = (user.filter(|u| !u.is_empty()), password) {
        let out = std::process::Command::new("net")
            .args(["use", path, password, &format!("/user:{user}"), "/persistent:no"])
            .output()
            .map_err(|e| e.to_string())?;
        // Error 1219: already connected to that server with other credentials; error 85: the
        // name is taken. Both leave the share reachable.
        let text = String::from_utf8_lossy(&out.stderr).to_string() + &String::from_utf8_lossy(&out.stdout);
        if !out.status.success() && !text.contains("1219") && !text.contains(" 85") {
            return Err(po_i18n::t!("projects.share_refused", path = path, err = text.trim()));
        }
        if remember {
            let server = path.trim_start_matches('\\').split('\\').next().unwrap_or_default();
            let _ = std::process::Command::new("cmdkey").args([&format!("/add:{server}"), &format!("/user:{user}"), &format!("/pass:{password}")]).output();
        }
    }
    if Path::new(path).is_dir() { Ok(()) } else { Err(po_i18n::t!("projects.share_needs_login", path = path)) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pos_own_folders_are_no_projects() {
        assert!(technical("C:\\Users\\me\\AppData\\Roaming\\po\\labs\\workspace"));
        assert!(technical("C:/Users/me/AppData/Roaming/po/labs/trials/abc"));
        assert!(technical("C:\\Users\\me\\.claude\\jobs\\x\\tmp\\cockpit-test"));
        assert!(!technical("D:\\Projets\\comfyui"));
        if let Some(temp) = std::env::var_os("TEMP") {
            assert!(technical(&PathBuf::from(temp).join("scratch").display().to_string()));
        }
    }

    #[test]
    fn the_folder_picker_lists_folders_only_by_name() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("b-project")).unwrap();
        std::fs::create_dir(dir.path().join("A-project")).unwrap();
        std::fs::create_dir(dir.path().join(".git")).unwrap();
        std::fs::write(dir.path().join("notes.txt"), "x").unwrap();
        let names: Vec<String> = browse(Some(&dir.path().display().to_string())).unwrap().into_iter().map(|p| p.name).collect();
        assert_eq!(names, vec!["A-project", "b-project"]);
        assert!(!browse(None).unwrap().is_empty(), "somewhere to start");
    }
}
