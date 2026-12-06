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
    /// An image (or a GIF) the user chose as its icon, and one as its background: copies kept in
    /// Po's folder (`%APPDATA%/po/projects/<id>/`), whatever happens to where they came from.
    pub icon_image: Option<String>,
    pub background: Option<String>,
}

/// The image kinds a project takes, and what suits each: an icon square, a background tall.
pub const ICON_SIZE: (u32, u32) = (512, 512);
pub const BACKGROUND_SIZE: (u32, u32) = (1080, 1920);

fn images_dir(path: &str) -> Option<PathBuf> {
    let base = file()?.parent()?.join("projects");
    // One folder per project, named by a short fingerprint of its path.
    let key = path.to_lowercase().replace('\\', "/");
    let hash = key.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3));
    Some(base.join(format!("{hash:016x}")))
}

/// Sets a project's icon (`kind` "icon") or background ("background") from `bytes` named `name`,
/// or clears it with empty bytes. What suits that kind, and the image's own size, for the phone
/// to say whether it will be stretched.
pub fn set_image(path: &str, kind: &str, name: &str, bytes: &[u8]) -> Result<(Project, Option<(u32, u32)>), String> {
    let ext = Path::new(name).extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase).unwrap_or_default();
    if !bytes.is_empty() && !matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp") {
        return Err(po_i18n::t!("projects.not_an_image", name = name));
    }
    let mut list = load();
    let at = match list.iter().position(|p| same(&p.path, path)) {
        Some(at) => at,
        None => {
            list.push(Project { path: path.to_owned(), name: folder_name(path), added: now(), ..Default::default() });
            list.len() - 1
        }
    };
    let dir = images_dir(path).ok_or_else(|| "no settings folder".to_owned())?;
    let target = match kind {
        "icon" => &mut list[at].icon_image,
        "background" => &mut list[at].background,
        other => return Err(format!("unknown image kind: {other}")),
    };
    // The previous one goes: a project keeps one icon and one background.
    if let Some(old) = target.take() {
        let _ = std::fs::remove_file(old);
    }
    let mut size = None;
    if !bytes.is_empty() {
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let file = dir.join(format!("{kind}-{}.{ext}", now().replace([':', '-'], "")));
        std::fs::write(&file, bytes).map_err(|e| e.to_string())?;
        size = image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format().ok().and_then(|r| r.into_dimensions().ok());
        *target = Some(file.display().to_string());
    }
    let project = list[at].clone();
    save(&list)?;
    Ok((project, size))
}

/// An image of the PC (`source`) taken as a project's icon or background.
pub fn set_image_from(path: &str, kind: &str, source: &str) -> Result<(Project, Option<(u32, u32)>), String> {
    let meta = std::fs::metadata(source).map_err(|e| format!("{source}: {e}"))?;
    if meta.len() > 20 * 1024 * 1024 {
        return Err(po_i18n::t!("projects.image_too_big", max = 20));
    }
    let bytes = std::fs::read(source).map_err(|e| format!("{source}: {e}"))?;
    set_image(path, kind, source, &bytes)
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
    // The anchor of a folder of another machine is in Po's data, yet it is the user's project.
    if crate::remote_project::spec_at(Path::new(path)).is_some() {
        return false;
    }
    let p = path.replace('\\', "/").to_lowercase();
    // The Studio's workflows: the sessions that make them ("Make one with Po") are the user's.
    let studio = crate::video::load_config().map(|c| c.workflows_dir.replace('\\', "/").to_lowercase().trim_end_matches('/').to_owned());
    if studio.is_some_and(|w| !w.is_empty() && p.trim_end_matches('/') == w) {
        return false;
    }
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
/// With `images`, the folder's images come after its subfolders (to take one from the PC).
pub fn browse_with(path: Option<&str>, images: bool) -> Result<Vec<Place>, String> {
    let Some(path) = path.map(str::trim).filter(|p| !p.is_empty()) else { return Ok(starts()) };
    let entries = std::fs::read_dir(path).map_err(|e| po_i18n::t!("projects.cannot_read", path = path, err = e))?;
    let entries: Vec<std::fs::DirEntry> = entries.flatten().collect();
    let mut pictures: Vec<Place> = Vec::new();
    if images {
        pictures = entries
            .iter()
            .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
            .filter(|e| {
                let p = e.path();
                p.extension().and_then(|x| x.to_str()).is_some_and(|x| matches!(x.to_ascii_lowercase().as_str(), "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp"))
            })
            .map(|e| Place { name: e.file_name().to_string_lossy().into_owned(), path: e.path().display().to_string(), file: true })
            .collect();
        pictures.sort_by_key(|p| p.name.to_lowercase());
    }
    let mut places: Vec<Place> = entries
        .into_iter()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            (!name.starts_with('.') && !name.starts_with('$') && !hidden(&e.path())).then(|| Place { name, path: e.path().display().to_string(), file: false })
        })
        .collect();
    places.sort_by_key(|p| p.name.to_lowercase());
    places.extend(pictures);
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
                places.push(Place { name: sub.to_owned(), path: dir.display().to_string(), file: false });
            }
        }
        places.push(Place { name: folder_name(&home.display().to_string()), path: home.display().to_string(), file: false });
    }
    if cfg!(windows) {
        for letter in b'A'..=b'Z' {
            let root = format!("{}:\\", letter as char);
            if Path::new(&root).is_dir() {
                places.push(Place { name: format!("{}:", letter as char), path: root, file: false });
            }
        }
    } else {
        places.push(Place { name: "/".into(), path: "/".into(), file: false });
    }
    places
}

/// The subfolders of `path` and the files there that may be private keys (by their names);
/// `~/.ssh` when no path is given.
pub fn browse_keys(path: Option<&str>) -> Result<Vec<Place>, String> {
    let folder = match path.map(str::trim).filter(|p| !p.is_empty()) {
        Some(p) => PathBuf::from(p),
        None => po_remote::keys::default_folder().filter(|d| d.is_dir()).or_else(dirs::home_dir).ok_or("no home folder")?,
    };
    let entries: Vec<std::fs::DirEntry> = std::fs::read_dir(&folder).map_err(|e| po_i18n::t!("projects.cannot_read", path = folder.display(), err = e))?.flatten().collect();
    let mut places: Vec<Place> = Vec::new();
    if let Some(parent) = folder.parent() {
        places.push(Place { name: "..".into(), path: parent.display().to_string(), file: false });
    }
    let mut dirs: Vec<Place> = entries
        .iter()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .map(|e| Place { name: e.file_name().to_string_lossy().into_owned(), path: e.path().display().to_string(), file: false })
        .collect();
    dirs.sort_by_key(|p| p.name.to_lowercase());
    let mut keys: Vec<Place> = entries
        .iter()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()) && po_remote::keys::looks_like_key(&e.file_name().to_string_lossy()))
        .filter(|e| e.metadata().is_ok_and(|m| m.len() < 64 * 1024))
        .map(|e| Place { name: e.file_name().to_string_lossy().into_owned(), path: e.path().display().to_string(), file: true })
        .collect();
    keys.sort_by_key(|p| p.name.to_lowercase());
    places.extend(dirs);
    places.extend(keys);
    Ok(places)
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

    /// A protected share of the network (`PO_TEST_SMB=\\server\share|user|password`): refused
    /// without its login, connected with it, its folders listed, a folder of it made a project;
    /// everything undone after (the connection, the remembered password, the project).
    #[test]
    #[ignore]
    #[cfg(windows)]
    fn a_protected_share_is_connected_browsed_and_imported() {
        let Ok(spec) = std::env::var("PO_TEST_SMB") else { return };
        let mut parts = spec.splitn(3, '|');
        let (share, user, password) = (parts.next().unwrap().to_owned(), parts.next().unwrap().to_owned(), parts.next().unwrap().to_owned());
        let server = share.trim_start_matches('\\').split('\\').next().unwrap().to_owned();
        let _ = std::process::Command::new("net").args(["use", &share, "/delete", "/y"]).output();
        let _ = std::process::Command::new("cmdkey").arg(format!("/delete:{server}")).output();
        assert!(connect_share(&share, None, None, false).is_err(), "no login: refused");
        assert!(connect_share(&share, Some(&user), Some("wrong"), false).is_err(), "a wrong password: refused");
        connect_share(&share, Some(&user), Some(&password), true).unwrap();
        let inside = browse_with(Some(&share), false).unwrap();
        assert!(inside.iter().any(|p| p.name == "projet-demo"), "{inside:?}");
        let folder = format!("{share}\\projet-demo");
        let project = add(&folder, Some("Démo SMB"), false, false).unwrap();
        assert!(Path::new(&project.path).join("hello.py").is_file());
        // Remembered by Windows: connected again by itself after the connection is dropped.
        let _ = std::process::Command::new("net").args(["use", &share, "/delete", "/y"]).output();
        assert!(Path::new(&folder).is_dir(), "the remembered password reconnects it");
        remove(&project.path).unwrap();
        let _ = std::process::Command::new("net").args(["use", &share, "/delete", "/y"]).output();
        let _ = std::process::Command::new("cmdkey").arg(format!("/delete:{server}")).output();
    }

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
        let names: Vec<String> = browse_with(Some(&dir.path().display().to_string()), false).unwrap().into_iter().map(|p| p.name).collect();
        assert_eq!(names, vec!["A-project", "b-project"]);
        assert!(!browse_with(None, false).unwrap().is_empty(), "somewhere to start");
    }
}

#[cfg(test)]
mod images {
    #[test]
    fn the_picker_lists_a_folders_images_after_its_subfolders_when_asked() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("sub")).unwrap();
        std::fs::write(dir.path().join("b.png"), "x").unwrap();
        std::fs::write(dir.path().join("a.GIF"), "x").unwrap();
        std::fs::write(dir.path().join("notes.txt"), "x").unwrap();
        let root = dir.path().display().to_string();
        let names: Vec<(String, bool)> = super::browse_with(Some(&root), true).unwrap().into_iter().map(|p| (p.name, p.file)).collect();
        assert_eq!(names, vec![("sub".to_owned(), false), ("a.GIF".to_owned(), true), ("b.png".to_owned(), true)]);
        assert_eq!(super::browse_with(Some(&root), false).unwrap().len(), 1);
    }
}

#[cfg(test)]
mod studio_folder {
    #[test]
    #[ignore]
    fn the_studio_folder_is_not_technical() {
        let dir = crate::video::load_config().unwrap().workflows_dir;
        eprintln!("{dir} technical: {}", super::technical(&dir));
    }
}
