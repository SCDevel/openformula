//! Self-update logic that does no I/O: version compare, the GitHub release reply, the URL
//! allowlist, the install folder's file names and the swap script. Compiled on every OS so
//! the tests run anywhere; the network and file swap are in `update_win.rs` (Windows only).
//!
//! `of-setup` includes this file too (`#[path]`), so it must use only `std`.

use std::path::{Path, PathBuf};

/// The running app's version.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
/// GitHub's newest non-draft, non-prerelease release.
pub const LATEST_RELEASE_URL: &str = "https://api.github.com/repos/SCDevel/openformula/releases/latest";
/// The release asset holding the Windows app (not the setup exe).
pub const ASSET_NAME: &str = "openformula-x86_64-pc-windows-msvc.exe";
/// Largest download accepted.
pub const MAX_DOWNLOAD_BYTES: u64 = 150 * 1024 * 1024;
/// Hosts a release check or download may contact (HTTPS only).
pub const ALLOWED_HOSTS: [&str; 4] =
    ["github.com", "release-assets.githubusercontent.com", "objects.githubusercontent.com", "api.github.com"];

/// `1.2.3` or `v1.2.3` (build metadata after `+` ignored). Pre-releases and anything else: `None`.
pub fn parse_version(s: &str) -> Option<(u64, u64, u64)> {
    let s = s.trim();
    let s = s.strip_prefix(['v', 'V']).unwrap_or(s);
    let s = s.split('+').next()?;
    let mut parts = s.split('.');
    let mut next = || -> Option<u64> {
        let p = parts.next()?;
        if p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        p.parse().ok()
    };
    let v = (next()?, next()?, next()?);
    parts.next().is_none().then_some(v)
}

/// True only when `candidate` parses and is strictly newer than `current`.
pub fn is_newer(current: &str, candidate: &str) -> bool {
    match (parse_version(current), parse_version(candidate)) {
        (Some(c), Some(n)) => n > c,
        _ => false,
    }
}

/// HTTPS on an allowed host, default port, no user info.
pub fn url_allowed(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("https://") else { return false };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.contains(['@', ':', '\\']) {
        return false;
    }
    let host = authority.to_ascii_lowercase();
    ALLOWED_HOSTS.contains(&host.as_str())
}

/// What a release check found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Check {
    UpToDate,
    /// A newer release exists but has no Windows asset (or its URL is not allowed).
    NoWindowsBuild { version: String },
    Available(Offer),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Offer {
    pub version: String,
    pub url: String,
}

/// Read GitHub's `releases/latest` reply. `None` when the body is not a release object.
pub fn check_release(current: &str, body: &str) -> Option<Check> {
    let json = Json::parse(body)?;
    let tag = json.get("tag_name")?.as_str()?;
    if !is_newer(current, tag) {
        return Some(Check::UpToDate);
    }
    let version = tag.trim().trim_start_matches(['v', 'V']).to_string();
    let url = json
        .get("assets")
        .and_then(Json::as_array)
        .into_iter()
        .flatten()
        .find(|a| a.get("name").and_then(Json::as_str) == Some(ASSET_NAME))
        .and_then(|a| a.get("browser_download_url")?.as_str())
        .filter(|u| url_allowed(u));
    Some(match url {
        Some(url) => Check::Available(Offer { version, url: url.to_string() }),
        None => Check::NoWindowsBuild { version },
    })
}

/// The copy of the app that is running.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunningCopy {
    /// Put in place by setup; the only one that updates itself.
    Installed,
    /// Installed, with a download or swap from an earlier update still there.
    UpdatePending,
    Portable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpdateTask {
    Checking,
    Installing,
}

/// What Settings → Updates shows. A check only records what it found; the download starts
/// from the offer [`Updater::begin_install`] hands out, and nothing else hands one out.
#[derive(Debug, Default)]
pub struct Updater {
    task: Option<UpdateTask>,
    /// (ok, message)
    status: Option<(bool, String)>,
    offer: Option<Offer>,
}

impl Updater {
    pub fn task(&self) -> Option<UpdateTask> {
        self.task
    }
    pub fn status(&self) -> Option<&(bool, String)> {
        self.status.as_ref()
    }
    /// The update Install update would install; `None` hides the button.
    pub fn installable(&self) -> Option<&Offer> {
        self.offer.as_ref().filter(|_| self.task.is_none())
    }
    /// False when a check or an install is already running.
    pub fn begin_check(&mut self, manual: bool) -> bool {
        if self.task.is_some() {
            return false;
        }
        self.task = Some(UpdateTask::Checking);
        self.offer = None;
        self.status = manual.then(|| (true, "Checking for updates…".into()));
        true
    }
    /// Record a check's result. The check at startup (`manual` false) only reports an update
    /// that can be installed.
    pub fn finish_check(&mut self, manual: bool, result: Result<Check, String>, copy: RunningCopy) {
        self.task = None;
        let status = match result {
            Err(e) => (false, format!("Could not check for updates: {e}.")),
            Ok(Check::UpToDate) => (true, format!("OpenFormula {VERSION} is up to date.")),
            Ok(Check::NoWindowsBuild { version }) => (true, format!("Version {version} is out, but it has no Windows build yet.")),
            Ok(Check::Available(offer)) => match copy {
                RunningCopy::Portable => (
                    true,
                    format!("Version {} is available. Only the copy installed by openformula-setup updates itself.", offer.version),
                ),
                RunningCopy::UpdatePending => (
                    true,
                    "An update was already started. Restart OpenFormula. If this message stays, run openformula-setup.".into(),
                ),
                RunningCopy::Installed => {
                    let msg = format!("Version {} is available.", offer.version);
                    self.offer = Some(offer);
                    (true, msg)
                }
            },
        };
        if manual || self.offer.is_some() {
            self.status = Some(status);
        }
    }
    /// The person pressed Install update: the offer to download, once.
    pub fn begin_install(&mut self) -> Option<Offer> {
        let offer = self.installable()?.clone();
        self.task = Some(UpdateTask::Installing);
        Some(offer)
    }
    /// The offer stays, so Install update can be pressed again.
    pub fn install_failed(&mut self, error: &str) {
        self.task = None;
        self.status = Some((false, format!("Update failed: {error}. OpenFormula was not changed.")));
    }
}

/// A downloaded file is kept only if it looks like a Windows executable.
pub fn looks_like_exe(head: &[u8]) -> bool {
    head.starts_with(b"MZ")
}

/// The per-user install folder, `%LOCALAPPDATA%\OpenFormula`.
pub fn install_dir_from(local_app_data: Option<&Path>) -> Option<PathBuf> {
    local_app_data.filter(|p| !p.as_os_str().is_empty()).map(|p| p.join("OpenFormula"))
}

pub const EXE: &str = "openformula.exe";
pub const OLD: &str = "openformula.exe.old";
pub const DOWNLOAD: &str = "openformula.exe.download";
pub const SCRIPT: &str = "apply-update.cmd";

/// Files the installer and updater own inside the install folder. Nothing else there, and
/// nothing in the user-data folder, is ever written or deleted.
pub struct InstallPaths {
    pub dir: PathBuf,
}

impl InstallPaths {
    pub fn new(dir: PathBuf) -> Self {
        Self { dir }
    }
    pub fn exe(&self) -> PathBuf {
        self.dir.join(EXE)
    }
    pub fn old(&self) -> PathBuf {
        self.dir.join(OLD)
    }
    pub fn download(&self) -> PathBuf {
        self.dir.join(DOWNLOAD)
    }
    pub fn script(&self) -> PathBuf {
        self.dir.join(SCRIPT)
    }
    /// The shortcuts' icon, written by setup.
    #[allow(dead_code)]
    pub fn icon(&self) -> PathBuf {
        self.dir.join("openformula.ico")
    }
    /// Everything uninstall removes from the install folder (used by of-setup).
    #[allow(dead_code)]
    pub fn owned_files(&self) -> [PathBuf; 5] {
        [self.exe(), self.old(), self.download(), self.script(), self.icon()]
    }
    /// Left behind by a finished update; removed on the next start.
    pub fn leftovers(&self) -> [PathBuf; 2] {
        [self.old(), self.script()]
    }
    /// A download or a pending swap: a second update must wait.
    pub fn update_pending(&self) -> bool {
        self.download().exists() || self.script().exists()
    }
}

/// Wait for the app to exit, swap the download in (rolling back if that fails), start the app.
/// Runs from the install folder and touches only the files named in [`InstallPaths`].
pub fn apply_script() -> String {
    [
        "@echo off",
        "setlocal",
        "cd /d \"%~dp0\"",
        &format!("del \"{OLD}\" >nul 2>&1"),
        "set tries=0",
        ":wait",
        &format!("ren \"{EXE}\" \"{OLD}\" >nul 2>&1 && goto swap"),
        "set /a tries+=1",
        "if %tries% geq 30 goto done",
        "ping -n 2 127.0.0.1 >nul",
        "goto wait",
        ":swap",
        &format!("ren \"{DOWNLOAD}\" \"{EXE}\" >nul 2>&1 && goto done"),
        &format!("ren \"{OLD}\" \"{EXE}\" >nul 2>&1"),
        ":done",
        &format!("del \"{DOWNLOAD}\" >nul 2>&1"),
        &format!("start \"\" \"%~dp0{EXE}\""),
        "",
    ]
    .join("\r\n")
}

// -----------------------------------------------------------------------------------------
// A small JSON reader: enough for GitHub's release object.
// -----------------------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub enum Json {
    Null,
    Bool(bool),
    Num(f64),
    Str(String),
    Arr(Vec<Json>),
    Obj(Vec<(String, Json)>),
}

impl Json {
    pub fn parse(s: &str) -> Option<Json> {
        let mut p = Parser { b: s.as_bytes(), i: 0, depth: 0 };
        let v = p.value()?;
        p.ws();
        (p.i == p.b.len()).then_some(v)
    }
    pub fn get(&self, key: &str) -> Option<&Json> {
        match self {
            Json::Obj(kv) => kv.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Json::Str(s) => Some(s),
            _ => None,
        }
    }
    pub fn as_array(&self) -> Option<&[Json]> {
        match self {
            Json::Arr(a) => Some(a),
            _ => None,
        }
    }
}

struct Parser<'a> {
    b: &'a [u8],
    i: usize,
    depth: usize,
}

impl Parser<'_> {
    fn ws(&mut self) {
        while matches!(self.b.get(self.i), Some(b' ' | b'\t' | b'\n' | b'\r')) {
            self.i += 1;
        }
    }
    fn eat(&mut self, c: u8) -> Option<()> {
        self.ws();
        (self.b.get(self.i) == Some(&c)).then(|| self.i += 1)
    }
    fn lit(&mut self, word: &str, v: Json) -> Option<Json> {
        self.b[self.i..].starts_with(word.as_bytes()).then(|| {
            self.i += word.len();
            v
        })
    }
    fn value(&mut self) -> Option<Json> {
        self.ws();
        match *self.b.get(self.i)? {
            b'{' => self.nested(Self::object),
            b'[' => self.nested(Self::array),
            b'"' => self.string().map(Json::Str),
            b't' => self.lit("true", Json::Bool(true)),
            b'f' => self.lit("false", Json::Bool(false)),
            b'n' => self.lit("null", Json::Null),
            _ => self.number(),
        }
    }
    fn nested(&mut self, f: fn(&mut Self) -> Option<Json>) -> Option<Json> {
        self.depth += 1;
        if self.depth > 64 {
            return None;
        }
        let v = f(self);
        self.depth -= 1;
        v
    }
    fn object(&mut self) -> Option<Json> {
        self.eat(b'{')?;
        let mut kv = Vec::new();
        if self.eat(b'}').is_some() {
            return Some(Json::Obj(kv));
        }
        loop {
            self.ws();
            let k = self.string()?;
            self.eat(b':')?;
            kv.push((k, self.value()?));
            if self.eat(b',').is_none() {
                self.eat(b'}')?;
                return Some(Json::Obj(kv));
            }
        }
    }
    fn array(&mut self) -> Option<Json> {
        self.eat(b'[')?;
        let mut a = Vec::new();
        if self.eat(b']').is_some() {
            return Some(Json::Arr(a));
        }
        loop {
            a.push(self.value()?);
            if self.eat(b',').is_none() {
                self.eat(b']')?;
                return Some(Json::Arr(a));
            }
        }
    }
    fn number(&mut self) -> Option<Json> {
        let start = self.i;
        while matches!(self.b.get(self.i), Some(b'0'..=b'9' | b'-' | b'+' | b'.' | b'e' | b'E')) {
            self.i += 1;
        }
        std::str::from_utf8(&self.b[start..self.i]).ok()?.parse().ok().map(Json::Num)
    }
    fn hex4(&mut self) -> Option<u32> {
        let h = std::str::from_utf8(self.b.get(self.i..self.i + 4)?).ok()?;
        self.i += 4;
        u32::from_str_radix(h, 16).ok()
    }
    fn string(&mut self) -> Option<String> {
        if self.b.get(self.i) != Some(&b'"') {
            return None;
        }
        self.i += 1;
        let mut out: Vec<u8> = Vec::new();
        loop {
            let c = *self.b.get(self.i)?;
            self.i += 1;
            match c {
                b'"' => return String::from_utf8(out).ok(),
                b'\\' => {
                    let e = *self.b.get(self.i)?;
                    self.i += 1;
                    let ch = match e {
                        b'"' => '"',
                        b'\\' => '\\',
                        b'/' => '/',
                        b'b' => '\u{8}',
                        b'f' => '\u{c}',
                        b'n' => '\n',
                        b'r' => '\r',
                        b't' => '\t',
                        b'u' => {
                            let hi = self.hex4()?;
                            let code = if (0xD800..0xDC00).contains(&hi) {
                                if self.b.get(self.i..self.i + 2)? != b"\\u" {
                                    return None;
                                }
                                self.i += 2;
                                let lo = self.hex4()?;
                                if !(0xDC00..0xE000).contains(&lo) {
                                    return None;
                                }
                                0x10000 + ((hi - 0xD800) << 10) + (lo - 0xDC00)
                            } else {
                                hi
                            };
                            char::from_u32(code)?
                        }
                        _ => return None,
                    };
                    let mut buf = [0u8; 4];
                    out.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
                }
                0..=0x1f => return None,
                _ => out.push(c),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions() {
        assert_eq!(parse_version("v1.2.3"), Some((1, 2, 3)));
        assert_eq!(parse_version("0.10.0+build5"), Some((0, 10, 0)));
        assert!(is_newer("0.1.0", "v0.1.1"));
        assert!(is_newer("0.1.0", "0.2.0"));
        assert!(is_newer("0.9.9", "v1.0.0"));
        assert!(is_newer("0.9.0", "0.10.0"));
        assert!(!is_newer("0.1.0", "v0.1.0"));
        assert!(!is_newer("0.2.0", "v0.1.9"));
        for bad in ["", "v", "latest", "1.2", "1.2.3.4", "v1.2.x", "1.2.3-beta", "vv1.2.3", " 1..3", "-1.2.3"] {
            assert_eq!(parse_version(bad), None, "{bad:?}");
            assert!(!is_newer("0.1.0", bad), "{bad:?}");
        }
        assert!(!is_newer("garbage", "9.9.9"));
    }

    #[test]
    fn urls() {
        for ok in [
            "https://github.com/SCDevel/openformula/releases/download/v0.2.0/openformula-x86_64-pc-windows-msvc.exe",
            "https://release-assets.githubusercontent.com/github-production-release-asset/1?sig=x",
            "https://objects.githubusercontent.com/x",
            "https://api.github.com/repos/SCDevel/openformula/releases/latest",
            "https://GitHub.com/x",
        ] {
            assert!(url_allowed(ok), "{ok}");
        }
        for bad in [
            "http://github.com/x",
            "https://evil.com/github.com",
            "https://github.com.evil.com/x",
            "https://evilgithub.com/x",
            "https://github.com@evil.com/x",
            "https://user@github.com/x",
            "https://github.com:8443/x",
            "https://raw.githubusercontent.com/x",
            "ftp://github.com/x",
            "https://",
            "github.com/x",
            "https://github.com\\@evil.com/",
        ] {
            assert!(!url_allowed(bad), "{bad}");
        }
    }

    const RELEASE: &str = r#"{
      "tag_name": "v0.2.0", "name": "OpenFormula 0.2.0", "draft": false, "prerelease": false,
      "body": "Fixes \"quotes\", \\ and \u00e9 \ud83c\udfa8",
      "assets": [
        {"name": "openformula-setup.exe", "size": 1, "browser_download_url": "https://github.com/SCDevel/openformula/releases/download/v0.2.0/openformula-setup.exe"},
        {"name": "openformula-x86_64-pc-windows-msvc.exe", "size": 2.5e7, "uploader": null,
         "browser_download_url": "https://github.com/SCDevel/openformula/releases/download/v0.2.0/openformula-x86_64-pc-windows-msvc.exe"}
      ]
    }"#;

    #[test]
    fn picks_the_windows_asset() {
        assert_eq!(
            check_release("0.1.0", RELEASE),
            Some(Check::Available(Offer {
                version: "0.2.0".into(),
                url: "https://github.com/SCDevel/openformula/releases/download/v0.2.0/openformula-x86_64-pc-windows-msvc.exe".into(),
            }))
        );
        assert_eq!(check_release("0.2.0", RELEASE), Some(Check::UpToDate));
        assert_eq!(check_release("0.3.0", RELEASE), Some(Check::UpToDate));
        let other = RELEASE.replace("openformula-x86_64-pc-windows-msvc.exe\"", "openformula-x86_64-pc-windows-msvc.exe.zip\"");
        assert_eq!(check_release("0.1.0", &other), Some(Check::NoWindowsBuild { version: "0.2.0".into() }));
        let foreign = RELEASE.replace("https://github.com/SCDevel/openformula/releases/download/v0.2.0/openformula-x86_64", "https://evil.com/openformula-x86_64");
        assert_eq!(check_release("0.1.0", &foreign), Some(Check::NoWindowsBuild { version: "0.2.0".into() }));
        let bad_tag = RELEASE.replace("v0.2.0\"", "nightly\"");
        assert_eq!(check_release("0.1.0", &bad_tag), Some(Check::UpToDate));
        assert_eq!(check_release("0.1.0", r#"{"message":"Not Found"}"#), None);
        assert_eq!(check_release("0.1.0", "<html>"), None);
        assert_eq!(check_release("0.1.0", ""), None);
    }

    fn offer() -> Offer {
        Offer { version: "9.0.0".into(), url: "https://github.com/x".into() }
    }

    #[test]
    fn a_check_never_installs() {
        for manual in [true, false] {
            let mut u = Updater::default();
            assert!(u.begin_check(manual));
            assert_eq!(u.begin_install(), None, "nothing to install while checking");
            u.finish_check(manual, Ok(Check::Available(offer())), RunningCopy::Installed);
            assert_eq!(u.task(), None, "the check started something");
            assert_eq!(u.installable(), Some(&offer()));
            assert_eq!(u.status(), Some(&(true, "Version 9.0.0 is available.".into())));
        }
    }

    #[test]
    fn install_is_a_separate_step() {
        let mut u = Updater::default();
        assert_eq!(u.begin_install(), None);
        assert!(u.begin_check(true));
        assert!(!u.begin_check(true));
        u.finish_check(true, Ok(Check::Available(offer())), RunningCopy::Installed);
        assert_eq!(u.begin_install(), Some(offer()));
        assert_eq!(u.task(), Some(UpdateTask::Installing));
        assert_eq!(u.begin_install(), None, "a second press starts nothing");
        assert!(!u.begin_check(true));
        u.install_failed("no network");
        assert_eq!(u.installable(), Some(&offer()));
        // A later check replaces the offer.
        assert!(u.begin_check(true));
        u.finish_check(true, Ok(Check::UpToDate), RunningCopy::Installed);
        assert_eq!(u.installable(), None);
    }

    #[test]
    fn no_install_button_without_an_installable_update() {
        let available = || Ok(Check::Available(offer()));
        let cases: [(Result<Check, String>, RunningCopy, &str); 5] = [
            (available(), RunningCopy::Portable, "Only the copy installed by openformula-setup"),
            (available(), RunningCopy::UpdatePending, "already started"),
            (Ok(Check::UpToDate), RunningCopy::Installed, "up to date"),
            (Ok(Check::NoWindowsBuild { version: "9.0.0".into() }), RunningCopy::Installed, "no Windows build"),
            (Err("offline".into()), RunningCopy::Installed, "offline"),
        ];
        for (result, copy, text) in cases {
            let mut u = Updater::default();
            u.begin_check(true);
            u.finish_check(true, result.clone(), copy);
            assert_eq!(u.installable(), None, "{text}");
            assert!(u.status().unwrap().1.contains(text), "{text}");
            // The check at startup says nothing about these.
            let mut u = Updater::default();
            u.begin_check(false);
            u.finish_check(false, result, copy);
            assert_eq!((u.installable(), u.status()), (None, None), "{text}");
        }
    }

    #[test]
    fn json() {
        let j = Json::parse(RELEASE).unwrap();
        assert_eq!(j.get("body").and_then(Json::as_str), Some("Fixes \"quotes\", \\ and é 🎨"));
        assert_eq!(Json::parse(" [1, -2.5e3, true, false, null, {}] "), Some(Json::Arr(vec![
            Json::Num(1.0), Json::Num(-2500.0), Json::Bool(true), Json::Bool(false), Json::Null, Json::Obj(vec![]),
        ])));
        for bad in ["{", "[1,]", "{\"a\" 1}", "\"\\x\"", "\"a\nb\"", "[1] 2", "tru", "\"\\ud800\""] {
            assert_eq!(Json::parse(bad), None, "{bad:?}");
        }
        assert_eq!(Json::parse(&"[".repeat(100)), None);
    }

    #[test]
    fn exe_header() {
        assert!(looks_like_exe(b"MZ\x90\x00"));
        assert!(!looks_like_exe(b"<html>"));
        assert!(!looks_like_exe(b"M"));
        assert!(!looks_like_exe(b""));
    }

    #[test]
    fn paths_never_touch_user_data() {
        let local = Path::new("C:/Users/r/AppData/Local");
        let dir = install_dir_from(Some(local)).unwrap();
        assert_eq!(dir, local.join("OpenFormula"));
        assert_eq!(install_dir_from(Some(Path::new(""))), None);
        assert_eq!(install_dir_from(None), None);
        let p = InstallPaths::new(dir.clone());
        let roaming = Path::new("C:/Users/r/AppData/Roaming/OpenFormula");
        let all: Vec<PathBuf> = p.owned_files().into_iter().chain(p.leftovers()).collect();
        for f in &all {
            assert_eq!(f.parent(), Some(dir.as_path()), "{}", f.display());
            assert!(!f.starts_with(roaming), "{}", f.display());
            let name = f.file_name().unwrap().to_string_lossy().to_lowercase();
            assert!(!name.contains("sqlite"), "{name}");
        }
        assert!(!p.leftovers().contains(&p.exe()) && !p.leftovers().contains(&p.icon()));
        let script = apply_script().to_lowercase();
        for forbidden in ["sqlite", "appdata", "rmdir", "rd ", "/s", "del *", "taskkill"] {
            assert!(!script.contains(forbidden), "script mentions {forbidden:?}");
        }
        for name in [EXE, OLD, DOWNLOAD] {
            assert!(script.contains(name));
        }
    }
}
