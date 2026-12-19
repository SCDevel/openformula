//! `openformula-setup`: per-user Windows installer for OpenFormula.
//!
//! Copies `openformula.exe` from its own folder to `%LOCALAPPDATA%\OpenFormula\`, writes the
//! icon, a Start Menu shortcut and a desktop icon, and starts the app. Over an existing install
//! it replaces all of them and removes what an in-app update left behind. `--no-launch` skips the start, `--force` allows
//! installing an older version, `--uninstall` removes what setup and the updater put there.
//! Never touches the user data in `%APPDATA%\OpenFormula\` (`user.sqlite`). No admin rights.
//! On other systems it only says so.

// Shared with the app: version compare and the install folder's file names.
#[allow(dead_code)]
#[path = "../../of-app/src/update.rs"]
mod update;

#[cfg_attr(not(windows), allow(dead_code))]
mod files;
#[cfg(windows)]
mod install;

#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Debug, Default, PartialEq, Eq)]
struct Options {
    no_launch: bool,
    force: bool,
    uninstall: bool,
}

#[cfg_attr(not(windows), allow(dead_code))]
const USAGE: &str = "usage: openformula-setup [--no-launch] [--force] | --uninstall";

#[cfg_attr(not(windows), allow(dead_code))]
fn parse_args(args: impl IntoIterator<Item = String>) -> Result<Options, String> {
    let mut o = Options::default();
    for a in args {
        match a.as_str() {
            "--no-launch" => o.no_launch = true,
            "--force" => o.force = true,
            "--uninstall" => o.uninstall = true,
            _ => return Err(format!("unknown argument {a:?}\n{USAGE}")),
        }
    }
    Ok(o)
}

#[cfg(windows)]
fn main() {
    let code = match parse_args(std::env::args().skip(1)) {
        Ok(o) => install::run(&o),
        Err(e) => {
            eprintln!("{e}");
            2
        }
    };
    std::process::exit(code);
}

#[cfg(not(windows))]
fn main() {
    println!("openformula-setup installs OpenFormula on Windows only. Nothing was changed.");
    println!("On this system, build and run the app with cargo (see README.md).");
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(a: &[&str]) -> Result<Options, String> {
        parse_args(a.iter().map(|s| s.to_string()))
    }

    #[test]
    fn arguments() {
        assert_eq!(args(&[]), Ok(Options::default()));
        assert_eq!(args(&["--no-launch", "--force"]), Ok(Options { no_launch: true, force: true, uninstall: false }));
        assert_eq!(args(&["--uninstall"]), Ok(Options { uninstall: true, ..Default::default() }));
        assert!(args(&["--everything"]).is_err());
    }
}
