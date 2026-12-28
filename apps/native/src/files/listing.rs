use super::*;
use std::{fs, io};

pub(super) struct Entry {
    pub path: PathBuf,
    pub name: String,
    pub folder: bool,
    pub bytes: u64,
}

pub(super) struct Place {
    pub path: PathBuf,
    pub name: String,
    pub icon: Icon,
}

pub(crate) fn examples() -> Option<PathBuf> {
    Config::detect().ok().map(|c| c.resources.join("coach"))
}

pub(super) fn places(home: PathBuf, samples: Option<PathBuf>) -> Vec<Place> {
    let mut places = Vec::new();
    for (name, path, icon) in [
        ("桌面", dirs::desktop_dir(), Icon::Folder),
        ("下载", dirs::download_dir(), Icon::Download),
        ("示例数据", samples, Icon::BookOpen),
        ("文档", dirs::document_dir(), Icon::FileText),
        ("主目录", Some(home), Icon::FolderOpen),
    ] {
        if let Some(path) = path {
            places.push(Place {
                path,
                name: name.into(),
                icon,
            });
        }
    }
    #[cfg(windows)]
    {
        // The bitmask only queries the process drive map. Opening a network or
        // removable volume here would slow down unrelated dialogs.
        // SAFETY: GetLogicalDrives takes no arguments or pointers.
        let mask = unsafe { windows_sys::Win32::Storage::FileSystem::GetLogicalDrives() };
        for drive in b'A'..=b'Z' {
            if mask & (1 << (drive - b'A')) != 0 {
                let name = format!("{}:\\", drive as char);
                places.push(Place {
                    path: PathBuf::from(&name),
                    name,
                    icon: Icon::Folders,
                });
            }
        }
    }
    #[cfg(not(windows))]
    places.push(Place {
        path: PathBuf::from("/"),
        name: "根目录".into(),
        icon: Icon::Folders,
    });
    places
}

pub(super) enum Request {
    Browse(PathBuf),
    Back(PathBuf),
    Create(PathBuf),
    Open(Vec<PathBuf>),
    Folder(PathBuf),
    Save(PathBuf),
}
pub(super) enum Response {
    Listed {
        folder: PathBuf,
        items: Vec<Entry>,
        file: Option<PathBuf>,
        back: bool,
    },
    Chosen(Vec<PathBuf>, bool),
}

pub(super) fn child(folder: &Path, name: &str) -> Result<PathBuf, String> {
    let stem = name
        .split('.')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_uppercase();
    let reserved = matches!(
        stem.as_str(),
        "CON" | "AUX" | "PRN" | "NUL" | "CONIN$" | "CONOUT$"
    ) || (stem.len() == 4
        && (stem.starts_with("COM") || stem.starts_with("LPT"))
        && matches!(stem.as_bytes()[3], b'1'..=b'9'));
    if name.trim().is_empty()
        || name.ends_with([' ', '.'])
        || name.contains(['\\', '/', ':', '*', '?', '"', '<', '>', '|'])
        || name.chars().any(char::is_control)
        || Path::new(name).file_name() != Some(name.as_ref())
        || reserved
    {
        return Err("请输入有效的名称。要更换文件夹，请使用上方地址栏。".into());
    }
    Ok(folder.join(name))
}

pub(super) fn save_path(folder: &Path, name: &str, suggested: &str) -> Result<PathBuf, String> {
    let mut path = child(folder, name)?;
    if let Some(expected) = Path::new(suggested).extension() {
        if let Some(ext) = path.extension() {
            if !ext.eq_ignore_ascii_case(expected) {
                return Err(format!(
                    "请用 .{} 作为扩展名，或只填文件名。",
                    expected.to_string_lossy()
                ));
            }
        } else {
            path.set_extension(expected);
        }
    }
    Ok(path)
}

fn failure(path: &Path, error: io::Error) -> String {
    let detail = match error.kind() {
        io::ErrorKind::NotFound => "找不到该位置，请检查地址或重新选择。".to_string(),
        io::ErrorKind::PermissionDenied => "没有权限访问该位置，请选择其他文件夹。".to_string(),
        io::ErrorKind::AlreadyExists => "该名称已被占用，请换个名称。".to_string(),
        _ => error.to_string(),
    };
    format!(
        "{}  ·  {}",
        path.file_name()
            .unwrap_or(path.as_os_str())
            .to_string_lossy(),
        detail
    )
}

fn list(
    folder: PathBuf,
    file: Option<PathBuf>,
    kind: Kind,
    back: bool,
) -> Result<Response, String> {
    let mut items = vec![];
    for entry in fs::read_dir(&folder).map_err(|e| failure(&folder, e))? {
        let entry = entry.map_err(|e| failure(&folder, e))?;
        let path = entry.path();
        let Ok(mut meta) = entry.metadata() else {
            continue;
        };
        if meta.is_symlink() {
            let Ok(linked) = fs::metadata(&path) else {
                continue;
            };
            meta = linked;
        }
        if !meta.is_dir() && (!meta.is_file() || !kind.accepts(&path)) {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        items.push(Entry {
            path,
            name,
            folder: meta.is_dir(),
            bytes: meta.len(),
        });
    }
    items.sort_by_cached_key(|e| (!e.folder, e.name.to_lowercase()));
    // On Windows an existing file typed into the address bar can differ in
    // casing from its directory entry. Keep the real spelling for selection.
    #[cfg(windows)]
    let file = file.map(|path| {
        if kind != Kind::Save
            && !items.iter().any(|i| i.path == path)
            && let Some(entry) = items
                .iter()
                .find(|i| !i.folder && i.path.as_os_str().eq_ignore_ascii_case(path.as_os_str()))
        {
            entry.path.clone()
        } else {
            path
        }
    });
    Ok(Response::Listed {
        folder,
        items,
        file,
        back,
    })
}

pub(super) fn execute(request: Request, kind: Kind) -> Result<Response, String> {
    match request {
        Request::Back(path) => list(path, None, kind, true),
        Request::Create(path) => {
            fs::create_dir(&path).map_err(|e| failure(&path, e))?;
            list(path, None, kind, false)
        }
        Request::Browse(path) => {
            let path = std::path::absolute(&path).map_err(|e| failure(&path, e))?;
            match fs::metadata(&path) {
                Ok(meta) if meta.is_dir() => return list(path, None, kind, false),
                Err(e) if kind != Kind::Save || e.kind() != io::ErrorKind::NotFound => {
                    return Err(failure(&path, e));
                }
                Ok(meta) if !meta.is_file() => return Err("请选择普通文件或文件夹。".into()),
                _ => {}
            }
            if !kind.accepts(&path) {
                return Err(format!("请选择符合要求的文件。{}", kind.filter()));
            }
            let parent = path.parent().ok_or("找不到文件所在的文件夹。")?.to_owned();
            list(parent, Some(path), kind, false)
        }
        Request::Open(paths) => {
            if paths.is_empty() || (kind != Kind::Corpus && paths.len() != 1) {
                return Err("请重新选择文件。".into());
            }
            for path in &paths {
                if !kind.accepts(path)
                    || !fs::metadata(path).map_err(|e| failure(path, e))?.is_file()
                {
                    return Err("所选文件已发生变化，请刷新后重新选择。".into());
                }
            }
            Ok(Response::Chosen(paths, false))
        }
        Request::Folder(path) => {
            if !fs::metadata(&path).map_err(|e| failure(&path, e))?.is_dir() {
                return Err("请选择文件夹。".into());
            }
            Ok(Response::Chosen(vec![path], false))
        }
        Request::Save(path) => {
            let exists = match fs::symlink_metadata(&path) {
                Ok(meta) if meta.is_file() => true,
                Ok(_) => return Err("该名称已被文件夹或链接占用，请换个名称。".into()),
                Err(e) if e.kind() == io::ErrorKind::NotFound => false,
                Err(e) => return Err(failure(&path, e)),
            };
            Ok(Response::Chosen(vec![path], exists))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Kind, Path, Request, Response, child, execute, fs};
    #[test]
    fn save_format_is_checked_before_the_picker_closes() {
        let dir = Path::new("output");
        for ext in ["tfproj", "json"] {
            let suggested = format!("example.{ext}");
            let upper = suggested.to_uppercase();
            assert_eq!(
                super::save_path(dir, "example", &suggested).unwrap(),
                dir.join(&suggested)
            );
            assert_eq!(
                super::save_path(dir, &upper, &suggested).unwrap(),
                dir.join(&upper)
            );
            assert!(
                super::save_path(dir, "项目.csv", &suggested)
                    .unwrap_err()
                    .contains(ext)
            );
            assert!(super::save_path(dir, "../other", &suggested).is_err());
        }
    }
    #[test]
    fn a_folder_or_save_name_never_changes_the_directory() {
        let dir = Path::new("project");
        for bad in [
            "",
            ".",
            "..",
            "../outside",
            "a/b",
            r"a\b",
            "D:x",
            "x:stream",
            "PRN.csv",
            "coM1.json",
            "end.",
            "x ",
            "a\0b",
        ] {
            assert!(child(dir, bad).is_err(), "{bad:?}");
        }
        assert_eq!(
            child(dir, "年度 2025.csv").unwrap(),
            dir.join("年度 2025.csv")
        );
    }
    #[test]
    fn ordinary_browser_filters_and_rechecks_real_files_without_writing() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let csv = root.join("B.CSV");
        fs::write(&csv, b"first").unwrap();
        fs::write(root.join("a.xlsx"), b"").unwrap();
        fs::write(root.join("z.exe"), b"").unwrap();
        let dir = root.join("Z");
        let _ = execute(Request::Create(dir.clone()), Kind::Save).unwrap();
        assert!(execute(Request::Create(dir.clone()), Kind::Save).is_err());
        let Response::Listed { items, file, .. } =
            execute(Request::Browse(csv.clone()), Kind::Corpus).unwrap()
        else {
            panic!()
        };
        assert_eq!(file.as_ref(), Some(&csv));
        assert_eq!(
            items.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(),
            ["Z", "a.xlsx", "B.CSV"]
        );
        assert!(execute(Request::Open(vec![csv.clone()]), Kind::Plugin).is_err());
        assert!(matches!(
            execute(Request::Save(csv.clone()), Kind::Save),
            Ok(Response::Chosen(_, true))
        ));
        assert_eq!(fs::read(&csv).unwrap(), b"first");
        fs::remove_file(&csv).unwrap();
        assert!(execute(Request::Open(vec![csv.clone()]), Kind::Corpus).is_err());
        assert!(matches!(
            execute(Request::Save(csv), Kind::Save),
            Ok(Response::Chosen(_, false))
        ));
        assert!(matches!(
            execute(Request::Folder(dir), Kind::ModelRoot),
            Ok(Response::Chosen(_, false))
        ));
    }
}
