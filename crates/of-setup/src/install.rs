//! The Windows install and uninstall steps.

use std::io::{IsTerminal, Read};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use crate::update::{self, InstallPaths, EXE};
use crate::Options;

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

fn shortcut_path() -> Result<PathBuf, String> {
    Ok(env_dir("APPDATA")?.join(r"Microsoft\Windows\Start Menu\Programs\OpenFormula.lnk"))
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
        // Copy beside the target, then swap, so a failed copy never leaves half a program.
        let staging = paths.download();
        let copied = std::fs::copy(&src, &staging).and_then(|_| std::fs::rename(&staging, &target));
        if let Err(e) = copied {
            let _ = std::fs::remove_file(&staging);
            return Err(if is_lock(&e) {
                "OpenFormula is running. Close it, then run setup again. The installed copy was left as it was.".into()
            } else {
                format!("Could not copy to {}: {e}. The installed copy was left as it was.", target.display())
            });
        }
    }

    match write_shortcut(&target, &paths.dir) {
        Ok(lnk) => println!("Start Menu shortcut: {}", lnk.display()),
        Err(e) => eprintln!("The Start Menu shortcut could not be written: {e}"),
    }

    if o.no_launch {
        println!("Installed. Start OpenFormula from the Start Menu.");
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

/// One Start Menu shortcut through WScript.Shell; rewritten on every run.
fn write_shortcut(target: &Path, dir: &Path) -> Result<PathBuf, String> {
    let lnk = shortcut_path()?;
    if let Some(parent) = lnk.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    // Paths travel in environment variables, so no quoting of user names is needed.
    let script = "$s = (New-Object -ComObject WScript.Shell).CreateShortcut($env:OF_LNK); \
                  $s.TargetPath = $env:OF_TARGET; $s.WorkingDirectory = $env:OF_DIR; \
                  $s.Description = 'OpenFormula'; $s.Save()";
    let out = Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", script])
        .env("OF_LNK", &lnk)
        .env("OF_TARGET", target)
        .env("OF_DIR", dir)
        .stdin(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| e.to_string())?;
    if !out.status.success() || !lnk.exists() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }
    Ok(lnk)
}

/// Removes only the program, the updater's files and the shortcut. User data stays.
fn uninstall() -> Result<(), String> {
    let paths = install_paths()?;
    let mut failed = Vec::new();
    let mut locked = false;
    let shortcut = shortcut_path()?;
    for f in paths.owned_files().into_iter().chain([shortcut]) {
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
