//! Which files setup replaces, and how. Everything here is inside the install folder except the
//! two shortcuts; user data is never named. Compiled on every OS so the tests run anywhere.

use std::io;
use std::path::{Path, PathBuf};

use crate::update::InstallPaths;

/// Every file setup may write or remove. Install replaces them; uninstall removes them.
pub fn setup_files(paths: &InstallPaths, start_menu: PathBuf, desktop: Option<PathBuf>) -> Vec<PathBuf> {
    paths.owned_files().into_iter().chain([start_menu]).chain(desktop).collect()
}

/// Fill a file beside `target`, then swap it in, so a failure leaves the old `target` whole.
fn replace(paths: &InstallPaths, target: &Path, fill: impl FnOnce(&Path) -> io::Result<()>) -> io::Result<()> {
    let staging = paths.download();
    let r = fill(&staging).and_then(|_| std::fs::rename(&staging, target));
    if r.is_err() {
        let _ = std::fs::remove_file(&staging);
    }
    r
}

pub fn replace_exe(paths: &InstallPaths, src: &Path) -> io::Result<()> {
    replace(paths, &paths.exe(), |staging| std::fs::copy(src, staging).map(drop))
}

pub fn replace_icon(paths: &InstallPaths, icon: &[u8]) -> io::Result<()> {
    replace(paths, &paths.icon(), |staging| std::fs::write(staging, icon))
}

/// Remove what an earlier in-app update left behind. Call only once the new exe is in place:
/// after an interrupted swap, `openformula.exe.old` is the only program there is.
pub fn remove_update_leftovers(paths: &InstallPaths) -> Vec<(PathBuf, io::Error)> {
    [paths.old(), paths.download(), paths.script()]
        .into_iter()
        .filter_map(|f| match std::fs::remove_file(&f) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Some((f, e)),
            _ => None,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    /// A fresh `Local/OpenFormula` and `Roaming/OpenFormula` under the temp folder.
    struct Machine {
        root: PathBuf,
        paths: InstallPaths,
        data: PathBuf,
    }

    impl Machine {
        fn new(name: &str) -> Self {
            let root = std::env::temp_dir().join(format!("of-setup-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&root);
            let paths = InstallPaths::new(root.join("Local").join("OpenFormula"));
            let data = root.join("Roaming").join("OpenFormula");
            fs::create_dir_all(&paths.dir).unwrap();
            fs::create_dir_all(&data).unwrap();
            fs::write(data.join("user.sqlite"), "customers").unwrap();
            fs::write(paths.dir.join("notes.txt"), "not ours").unwrap();
            for f in paths.owned_files() {
                fs::write(f, "old").unwrap();
            }
            fs::write(root.join("new.exe"), "new exe").unwrap();
            Self { root, paths, data }
        }
        fn installed(&self) -> Vec<String> {
            let mut names: Vec<String> =
                fs::read_dir(&self.paths.dir).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
            names.sort();
            names
        }
        fn user_files_untouched(&self) {
            assert_eq!(fs::read_to_string(self.data.join("user.sqlite")).unwrap(), "customers");
            assert_eq!(fs::read_dir(&self.data).unwrap().count(), 1);
            assert_eq!(fs::read_to_string(self.paths.dir.join("notes.txt")).unwrap(), "not ours");
        }
    }

    impl Drop for Machine {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    #[test]
    fn the_list_is_the_program_and_its_shortcuts() {
        let local = Path::new("C:/Users/r/AppData/Local/OpenFormula");
        let data = Path::new("C:/Users/r/AppData/Roaming/OpenFormula");
        let start = PathBuf::from("C:/Users/r/AppData/Roaming/Microsoft/Windows/Start Menu/Programs/OpenFormula.lnk");
        let desktop = PathBuf::from("C:/Users/r/Desktop/OpenFormula.lnk");
        let files = setup_files(&InstallPaths::new(local.into()), start.clone(), Some(desktop.clone()));
        let mut expected: Vec<PathBuf> =
            ["openformula.exe", "openformula.exe.old", "openformula.exe.download", "apply-update.cmd", "openformula.ico"]
                .map(|n| local.join(n))
                .into();
        expected.extend([start, desktop]);
        assert_eq!(files, expected);
        for f in &files {
            assert!(!f.starts_with(data), "{}", f.display());
            assert!(!f.to_string_lossy().contains("sqlite"), "{}", f.display());
        }
    }

    #[test]
    fn replaces_program_files_and_nothing_else() {
        let m = Machine::new("replace");
        replace_exe(&m.paths, &m.root.join("new.exe")).unwrap();
        replace_icon(&m.paths, b"new icon").unwrap();
        assert!(remove_update_leftovers(&m.paths).is_empty());
        assert_eq!(fs::read_to_string(m.paths.exe()).unwrap(), "new exe");
        assert_eq!(fs::read_to_string(m.paths.icon()).unwrap(), "new icon");
        assert_eq!(m.installed(), ["notes.txt", "openformula.exe", "openformula.ico"]);
        m.user_files_untouched();
        // With nothing left behind there is nothing to report either.
        assert!(remove_update_leftovers(&m.paths).is_empty());
    }

    #[test]
    fn a_failed_copy_keeps_the_installed_program() {
        let m = Machine::new("failed");
        assert!(replace_exe(&m.paths, &m.root.join("missing.exe")).is_err());
        assert_eq!(fs::read_to_string(m.paths.exe()).unwrap(), "old");
        assert_eq!(fs::read_to_string(m.paths.icon()).unwrap(), "old");
        assert_eq!(fs::read_to_string(m.paths.old()).unwrap(), "old");
        // The copy works but the swap does not: a folder is in the way.
        fs::remove_file(m.paths.icon()).unwrap();
        fs::create_dir(m.paths.icon()).unwrap();
        assert!(replace_icon(&m.paths, b"new icon").is_err());
        assert!(m.paths.icon().is_dir() && !m.paths.download().exists());
        m.user_files_untouched();
    }
}
