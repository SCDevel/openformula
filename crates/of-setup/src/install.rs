//! The Windows install and uninstall steps.

use std::io::{IsTerminal, Read};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

use crate::files;
use crate::update::{self, InstallPaths, EXE};
use crate::Options;

/// The drop from the app's side bar on its dark background.
const ICON: &[u8] = include_bytes!("openformula.ico");

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
/// Windows errors for a file held open by a running program.
const ERROR_ACCESS_DENIED: i32 = 5;
const ERROR_SHARING_VIOLATION: i32 = 32;

pub fn run(o: &Options) -> i32 {
    let r = if o.uninstall { uninstall() } else { install(o) };
    match r {
        Ok(()) => 0,
        Err(msg) => {
            eprintln!("{msg}");
            if std::io::stdin().is_terminal() {
                eprintln!("Press Enter to close.");
                let _ = std::io::stdin().read(&mut [0u8]);
            }
            1
        }
    }
}

fn env_dir(name: &str) -> Result<PathBuf, String> {
    std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from).ok_or_else(|| format!("%{name}% is not set. Nothing was changed."))
}

fn install_paths() -> Result<InstallPaths, String> {
    let local = env_dir("LOCALAPPDATA")?;
    let dir = update::install_dir_from(Some(&local)).ok_or("%LOCALAPPDATA% is not set. Nothing was changed.")?;
    // The user's data lives in %APPDATA%\OpenFormula; never install on top of it.
    if let Ok(roaming) = env_dir("APPDATA") {
        if same_path(&dir, &roaming.join("OpenFormula")) {
            return Err(format!("{} is the user-data folder. Nothing was changed.", dir.display()));
        }
    }
    Ok(InstallPaths::new(dir))
}

fn start_menu_shortcut() -> Result<PathBuf, String> {
    Ok(env_dir("APPDATA")?.join(r"Microsoft\Windows\Start Menu\Programs\OpenFormula.lnk"))
}

/// Windows is asked for the desktop folder, because it can be redirected (OneDrive, a network drive).
fn desktop_shortcut() -> Result<PathBuf, String> {
    // UTF-8, so user names outside the console's code page survive.
    let script = "[Console]::OutputEncoding = New-Object System.Text.UTF8Encoding $false; \
                  [Environment]::GetFolderPath('Desktop')";
    let out = powershell(script, &[])?;
    let dir = String::from_utf8(out.stdout).map_err(|e| e.to_string())?;
    let dir = dir.trim_end_matches(['\r', '\n']);
    if dir.is_empty() {
        return Err("Windows did not report a desktop folder".into());
    }
    Ok(Path::new(dir).join("OpenFormula.lnk"))
}

/// Paths travel in environment variables, so no quoting of user names is needed.
fn powershell(script: &str, env: &[(&str, &Path)]) -> Result<Output, String> {
    let out = Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", script])
        .envs(env.iter().copied())
        .stdin(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }
    Ok(out)
}

fn same_path(a: &Path, b: &Path) -> bool {
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => a.as_os_str().eq_ignore_ascii_case(b.as_os_str()),
    }
}

fn is_lock(e: &std::io::Error) -> bool {
    matches!(e.raw_os_error(), Some(ERROR_ACCESS_DENIED | ERROR_SHARING_VIOLATION))
}

/// `openformula.exe --version` → `0.1.0`. Gives up after 10 s.
fn exe_version(exe: &Path) -> Option<String> {
    let mut child = Command::new(exe)
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .ok()?;
    let started = Instant::now();
    loop {
        match child.try_wait().ok()? {
            Some(_) => break,
            None if started.elapsed() > Duration::from_secs(10) => {
                // Our own child that did not answer --version; not a running copy of the app.
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
            None => std::thread::sleep(Duration::from_millis(50)),
        }
    }
    let mut out = String::new();
    child.stdout.take()?.read_to_string(&mut out).ok()?;
    let v = out.split_whitespace().last()?.to_string();
    update::parse_version(&v).map(|_| v)
}

fn install(o: &Options) -> Result<(), String> {
    let here = std::env::current_exe().map_err(|e| e.to_string())?;
    let src_dir = here.parent().ok_or("cannot find setup's folder")?;
    let src = src_dir.join(EXE);
    if !src.is_file() {
        return Err(format!(
            "{EXE} is not in {}.\nPut {EXE} and openformula-setup.exe in the same folder and run setup again. Nothing was changed.",
            src_dir.display()
        ));
    }
    let paths = install_paths()?;
    let target = paths.exe();

    if same_path(&src, &target) {
        println!("Running from the install folder; the program is already in place.");
    } else {
        let new_version = exe_version(&src).ok_or_else(|| format!("{} did not report its version. Nothing was changed.", src.display()))?;
        if target.exists() {
            match exe_version(&target) {
                Some(old) if update::is_newer(&new_version, &old) && !o.force => {
                    return Err(format!(
                        "OpenFormula {old} is installed, which is newer than {new_version}. Nothing was changed.\n\
                         Run openformula-setup --force to install {new_version} anyway."
                    ));
                }
                Some(old) => println!("Replacing OpenFormula {old} with {new_version}."),
                None => println!("Replacing the installed OpenFormula (its version could not be read) with {new_version}."),
            }
        } else {
            println!("Installing OpenFormula {new_version} to {}.", paths.dir.display());
        }
        std::fs::create_dir_all(&paths.dir).map_err(|e| format!("create {}: {e}", paths.dir.display()))?;
        if let Err(e) = files::replace_exe(&paths, &src) {
            return Err(if is_lock(&e) {
                "OpenFormula is running. Close it, then run setup again. The installed copy was left as it was.".into()
            } else {
                format!("Could not copy to {}: {e}. The installed copy was left as it was.", target.display())
            });
        }
    }

    // Without it the shortcuts still work, with the plain program icon.
    let icon = paths.icon();
    if let Err(e) = files::replace_icon(&paths, ICON) {
        eprintln!("The shortcut icon could not be written: {e}");
    }
    for (f, e) in files::remove_update_leftovers(&paths) {
        eprintln!("{} from an earlier update could not be removed: {e}", f.display());
    }

    // Each shortcut on its own: one that fails does not stop the other or undo the install.
    let mut places = Vec::new();
    for (name, place, lnk) in
        [("Start Menu shortcut", "the Start Menu", start_menu_shortcut()), ("desktop shortcut", "the desktop icon", desktop_shortcut())]
    {
        match lnk.and_then(|lnk| write_shortcut(&lnk, &target, &paths.dir, &icon).map(|_| lnk)) {
            Ok(lnk) => {
                println!("Wrote the {name}: {}", lnk.display());
                places.push(place);
            }
            Err(e) => eprintln!("The {name} could not be written: {e}"),
        }
    }

    if o.no_launch {
        if places.is_empty() {
            println!("Installed. Start OpenFormula from {}.", target.display());
        } else {
            println!("Installed. Start OpenFormula from {}.", places.join(" or "));
        }
        return Ok(());
    }
    Command::new(&target)
        .current_dir(&paths.dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map_err(|e| format!("Installed, but OpenFormula could not be started: {e}"))?;
    println!("Installed and started OpenFormula.");
    Ok(())
}

/// Writes one shortcut (Start Menu or desktop) through WScript.Shell; rewritten on every run.
/// `CreateShortcut` reads an existing one first, so its old arguments are cleared.
fn write_shortcut(lnk: &Path, target: &Path, dir: &Path, icon: &Path) -> Result<(), String> {
    if let Some(parent) = lnk.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let script = "$ErrorActionPreference = 'Stop'; \
                  $s = (New-Object -ComObject WScript.Shell).CreateShortcut($env:OF_LNK); \
                  $s.TargetPath = $env:OF_TARGET; $s.Arguments = ''; $s.WorkingDirectory = $env:OF_DIR; \
                  $s.Description = 'OpenFormula'; \
                  if (Test-Path -LiteralPath $env:OF_ICON) { $s.IconLocation = $env:OF_ICON + ',0' }; $s.Save()";
    let out = powershell(script, &[("OF_LNK", lnk), ("OF_TARGET", target), ("OF_DIR", dir), ("OF_ICON", icon)])?;
    if !lnk.exists() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }
    Ok(())
}

/// Removes only the program, the updater's files and the two shortcuts. User data stays.
fn uninstall() -> Result<(), String> {
    let paths = install_paths()?;
    let mut failed = Vec::new();
    let mut locked = false;
    let start_menu = start_menu_shortcut()?;
    let desktop = desktop_shortcut()
        .map_err(|e| eprintln!("The desktop folder was not found, so a desktop shortcut was not removed: {e}"))
        .ok();
    for f in files::setup_files(&paths, start_menu, desktop) {
        if !f.exists() {
            continue;
        }
        if let Err(e) = std::fs::remove_file(&f) {
            locked |= is_lock(&e);
            failed.push(format!("{}: {e}", f.display()));
        } else {
            println!("Removed {}", f.display());
        }
    }
    if !failed.is_empty() {
        let hint = if locked { "\nOpenFormula may be running. Close it and run the uninstall again." } else { "" };
        return Err(format!("Could not remove:\n  {}{hint}", failed.join("\n  ")));
    }
    // Only succeeds when the folder is now empty.
    let _ = std::fs::remove_dir(&paths.dir);
    println!("OpenFormula was removed. Your data in %APPDATA%\\OpenFormula was kept.");
    Ok(())
}
