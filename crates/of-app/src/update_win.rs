//! Windows self-update: release check, download, and the exe swap through `apply-update.cmd`.
//! Only the copy installed by `openformula-setup` in `%LOCALAPPDATA%\OpenFormula` updates
//! itself. The user-data folder (`%APPDATA%\OpenFormula`, `user.sqlite`) is never touched.

use std::io::{Read, Write};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gpui::{div, prelude::*, AnyElement, AsyncApp, ClickEvent, Context};

use crate::app::OpenFormula;
use crate::editor::Modal;
use crate::update::{self, Check, InstallPaths, Offer, VERSION};
use crate::theme;
use crate::widgets::*;

const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Default)]
pub struct Updater {
    /// A check or download is running.
    pub busy: bool,
    /// Last result of a check from Settings: (ok, message).
    pub status: Option<(bool, String)>,
}

fn install_paths() -> Option<InstallPaths> {
    let local = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
    update::install_dir_from(local.as_deref()).map(InstallPaths::new)
}

/// The install paths, only when the running exe is the installed one.
fn installed_here() -> Option<InstallPaths> {
    let paths = install_paths()?;
    let me = std::fs::canonicalize(std::env::current_exe().ok()?).ok()?;
    let installed = std::fs::canonicalize(paths.exe()).ok()?;
    (me == installed).then_some(paths)
}

fn agent(timeout: Duration) -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(10))
        .timeout_read(timeout)
        .redirects(0)
        .user_agent(&format!("OpenFormula/{VERSION}"))
        .build()
}

/// GET `url`, following up to five redirects, each of which must stay on the allowlist.
fn get(agent: &ureq::Agent, url: &str, overall: Option<Duration>) -> Result<ureq::Response, String> {
    let mut url = url.to_string();
    for _ in 0..6 {
        if !update::url_allowed(&url) {
            return Err(format!("refusing to contact {url}"));
        }
        let mut req = agent.get(&url).set("Accept", "application/vnd.github+json, application/octet-stream");
        if let Some(t) = overall {
            req = req.timeout(t);
        }
        let resp = match req.call() {
            Ok(r) => r,
            Err(ureq::Error::Status(404, _)) => return Err("no release is published yet".into()),
            Err(ureq::Error::Status(code, _)) => return Err(format!("the server answered {code}")),
            Err(e) => return Err(e.to_string()),
        };
        if (300..400).contains(&resp.status()) {
            url = resp.header("location").ok_or("redirect without a location")?.to_string();
            continue;
        }
        return Ok(resp);
    }
    Err("too many redirects".into())
}

fn fetch_check() -> Result<Check, String> {
    let resp = get(&agent(Duration::from_secs(10)), update::LATEST_RELEASE_URL, Some(Duration::from_secs(10)))?;
    let mut body = String::new();
    resp.into_reader().take(2 * 1024 * 1024).read_to_string(&mut body).map_err(|e| e.to_string())?;
    update::check_release(VERSION, &body).ok_or_else(|| "GitHub's reply was not a release".into())
}

/// Download to `openformula.exe.download`. Any failure removes the partial file.
fn download(url: &str, dest: &Path) -> Result<(), String> {
    let r = (|| -> Result<(), String> {
        let resp = get(&agent(Duration::from_secs(30)), url, None)?;
        let mut file = std::fs::File::create(dest).map_err(|e| format!("create {}: {e}", dest.display()))?;
        let n = std::io::copy(&mut resp.into_reader().take(update::MAX_DOWNLOAD_BYTES + 1), &mut file).map_err(|e| e.to_string())?;
        if n > update::MAX_DOWNLOAD_BYTES {
            return Err("the download is larger than 150 MB".into());
        }
        file.flush().map_err(|e| e.to_string())?;
        drop(file);
        let mut head = [0u8; 2];
        std::fs::File::open(dest).and_then(|mut f| f.read_exact(&mut head)).map_err(|e| e.to_string())?;
        if !update::looks_like_exe(&head) {
            return Err("the download is not a Windows program".into());
        }
        Ok(())
    })();
    if r.is_err() {
        let _ = std::fs::remove_file(dest);
    }
    r
}

/// Download, write `apply-update.cmd` and start it detached. Afterwards the app must quit.
fn stage_update(paths: &InstallPaths, offer: &Offer) -> Result<(), String> {
    if paths.update_pending() {
        return Err("an update is already being applied".into());
    }
    download(&offer.url, &paths.download())?;
    let started = std::fs::write(paths.script(), update::apply_script()).map_err(|e| e.to_string()).and_then(|_| {
        Command::new("cmd")
            .args(["/d", "/c", update::SCRIPT])
            .current_dir(&paths.dir)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW)
            .spawn()
            .map(drop)
            .map_err(|e| e.to_string())
    });
    if started.is_err() {
        let _ = std::fs::remove_file(paths.download());
        let _ = std::fs::remove_file(paths.script());
    }
    started
}

/// Run blocking work on its own thread; the UI thread polls for the result.
async fn off_ui_thread<T: Send + 'static>(cx: &AsyncApp, f: impl FnOnce() -> T + Send + 'static) -> T {
    let slot = Arc::new(Mutex::new(None));
    let s2 = slot.clone();
    std::thread::spawn(move || *s2.lock().unwrap() = Some(f()));
    loop {
        cx.background_executor().timer(Duration::from_millis(200)).await;
        if let Some(r) = slot.lock().unwrap().take() {
            return r;
        }
    }
}

impl OpenFormula {
    /// After the window is shown: clear a finished update's leftovers, then check quietly.
    /// Does nothing unless this is the installed copy.
    pub fn after_window_shown(&mut self, cx: &mut Context<Self>) {
        let Some(paths) = installed_here() else { return };
        self.updater.busy = true;
        cx.spawn(async move |this, cx| {
            let r = off_ui_thread(cx, move || {
                for f in paths.leftovers() {
                    let _ = std::fs::remove_file(f);
                }
                fetch_check()
            })
            .await;
            this.update(cx, |this, cx| this.on_check(false, r, cx)).ok();
        })
        .detach();
    }

    pub fn check_for_updates(&mut self, cx: &mut Context<Self>) {
        if self.updater.busy {
            return;
        }
        self.updater.busy = true;
        self.updater.status = Some((true, "Checking for updates…".into()));
        cx.notify();
        cx.spawn(async move |this, cx| {
            let r = off_ui_thread(cx, fetch_check).await;
            this.update(cx, |this, cx| this.on_check(true, r, cx)).ok();
        })
        .detach();
    }

    fn on_check(&mut self, manual: bool, r: Result<Check, String>, cx: &mut Context<Self>) {
        self.updater.busy = false;
        let status = match r {
            Err(e) => (false, format!("Could not check for updates: {e}.")),
            Ok(Check::UpToDate) => (true, format!("OpenFormula {VERSION} is up to date.")),
            Ok(Check::NoWindowsBuild { version }) => (true, format!("Version {version} is out, but it has no Windows build yet.")),
            Ok(Check::Available(offer)) => match installed_here() {
                None => (
                    true,
                    format!("Version {} is available. Only the copy installed by openformula-setup updates itself.", offer.version),
                ),
                Some(p) if p.update_pending() => (true, "An update is already being applied. Restart OpenFormula.".into()),
                Some(_) => {
                    let msg = format!("Version {} is available.", offer.version);
                    if self.modal.is_none() {
                        self.modal = Some(Modal::Update(offer));
                    }
                    (true, msg)
                }
            },
        };
        if manual {
            self.updater.status = Some(status);
        }
        cx.notify();
    }

    fn apply_update(&mut self, offer: Offer, cx: &mut Context<Self>) {
        if self.updater.busy {
            return;
        }
        let Some(paths) = installed_here() else { return };
        self.updater.busy = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let r = off_ui_thread(cx, move || stage_update(&paths, &offer)).await;
            this.update(cx, |this, cx| {
                this.updater.busy = false;
                match r {
                    Ok(()) => {
                        // Close both databases, then quit so the script can swap the exe.
                        this.user = None;
                        this.db = None;
                        cx.quit();
                    }
                    Err(e) => {
                        this.modal = None;
                        this.error = Some(format!("Update failed: {e}. OpenFormula was not changed."));
                        cx.notify();
                    }
                }
            })
            .ok();
        })
        .detach();
    }

    pub fn render_update_modal(&self, offer: &Offer, cx: &mut Context<Self>) -> AnyElement {
        let body = div().flex().flex_col().gap_2().child(format!("OpenFormula {} is available. You have {VERSION}.", offer.version)).child(
            div().text_xs().text_color(theme::dim()).child(
                "Update downloads it, closes OpenFormula, swaps the program and opens it again. Your customers, colors and settings are not touched.",
            ),
        );
        let busy = self.updater.busy;
        let offer = offer.clone();
        let footer = div()
            .flex_1()
            .flex()
            .gap_2()
            .child(div().flex_1())
            .child(button("update-later", None, "Later", Btn::Secondary).on_click(cx.listener(|this, _: &ClickEvent, w, cx| this.close_modal(w, cx))))
            .child(if busy {
                button("update-now", None, "Downloading…", Btn::Secondary)
            } else {
                button("update-now", None, "Update", Btn::Primary)
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.apply_update(offer.clone(), cx)))
            });
        modal_frame("Update available", 480., body, footer).into_any_element()
    }

    /// The Settings section: version and Check for updates.
    pub fn render_update_settings(&self, cx: &mut Context<Self>) -> gpui::Div {
        let st = &self.updater;
        let card = card()
            .child(labeled("Version", div().child(VERSION)))
            .child(
                div().flex().items_center().gap_3().child(if st.busy {
                    button("set-check-updates", None, "Checking…", Btn::Secondary)
                } else {
                    button("set-check-updates", None, "Check for updates", Btn::Secondary)
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.check_for_updates(cx)))
                }),
            )
            .children(st.status.clone().map(|(ok, msg)| div().text_color(if ok { theme::ok() } else { theme::danger() }).child(msg)));
        div().flex().flex_col().gap_4().child(section_title("Updates")).child(card).child(
            div().text_xs().text_color(theme::dim()).child("OpenFormula also checks once each time it starts."),
        )
    }
}
