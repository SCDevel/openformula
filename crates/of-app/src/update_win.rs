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

use crate::app::{OpenFormula, Page};
use crate::editor::Modal;
use crate::settings::Section;
use crate::update::{self, Check, InstallPaths, Offer, RunningCopy, UpdateTask, VERSION};
use crate::theme;
use crate::widgets::*;

const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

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

fn running_copy() -> RunningCopy {
    match installed_here() {
        None => RunningCopy::Portable,
        Some(p) if p.update_pending() => RunningCopy::UpdatePending,
        Some(_) => RunningCopy::Installed,
    }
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
    /// Does nothing unless this is the installed copy. Never downloads an update.
    pub fn after_window_shown(&mut self, cx: &mut Context<Self>) {
        let Some(paths) = installed_here() else { return };
        if !self.updater.begin_check(false) {
            return;
        }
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

    /// Asks GitHub and shows the answer in Settings. Never downloads an update.
    pub fn check_for_updates(&mut self, cx: &mut Context<Self>) {
        if !self.updater.begin_check(true) {
            return;
        }
        cx.notify();
        cx.spawn(async move |this, cx| {
            let r = off_ui_thread(cx, fetch_check).await;
            this.update(cx, |this, cx| this.on_check(true, r, cx)).ok();
        })
        .detach();
    }

    fn on_check(&mut self, manual: bool, r: Result<Check, String>, cx: &mut Context<Self>) {
        self.updater.finish_check(manual, r, running_copy());
        // Found at startup, where Settings is not open: say so, unless a dialog is in use.
        if !manual && self.modal.is_none() {
            if let Some(offer) = self.updater.installable() {
                self.modal = Some(Modal::UpdateNotice { version: offer.version.clone() });
            }
        }
        cx.notify();
    }

    /// Install update: the only caller of [`stage_update`].
    fn install_update(&mut self, cx: &mut Context<Self>) {
        let Some(paths) = installed_here() else { return };
        let Some(offer) = self.updater.begin_install() else { return };
        // Keeps the app as it is until it closes, so no edit is begun and then lost.
        self.modal = Some(Modal::Updating { version: offer.version.clone() });
        cx.notify();
        cx.spawn(async move |this, cx| {
            let r = off_ui_thread(cx, move || stage_update(&paths, &offer)).await;
            this.update(cx, |this, cx| match r {
                Ok(()) => {
                    // Close both databases, then quit so the script can swap the exe.
                    this.user = None;
                    this.db = None;
                    cx.quit();
                }
                Err(e) => {
                    this.modal = None;
                    this.updater.install_failed(&e);
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    pub fn render_update_notice(&self, version: &str, cx: &mut Context<Self>) -> AnyElement {
        let body = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(format!("OpenFormula {version} is available. You have {VERSION}."))
            .child(div().text_xs().text_color(theme::dim()).child("Nothing is installed until you choose Install update in Settings → Updates."));
        let footer = div()
            .flex_1()
            .flex()
            .gap_2()
            .child(div().flex_1())
            .child(button("update-later", None, "Later", Btn::Secondary).on_click(cx.listener(|this, _: &ClickEvent, w, cx| this.close_modal(w, cx))))
            .child(button("update-open", None, "Open Updates", Btn::Primary).on_click(cx.listener(|this, _: &ClickEvent, w, cx| {
                this.modal = None;
                this.settings.section = Section::Updates;
                this.go(Page::Settings, w, cx);
            })));
        modal_frame("Update available", 480., body, footer).into_any_element()
    }

    pub fn render_updating(&self, version: &str) -> AnyElement {
        let body = format!("Downloading OpenFormula {version}. OpenFormula closes and opens again when it is done.");
        modal_frame("Installing update", 480., div().child(body), div()).into_any_element()
    }

    /// The Settings section: version, Check for updates and, once one is found, Install update.
    pub fn render_update_settings(&self, cx: &mut Context<Self>) -> gpui::Div {
        let st = &self.updater;
        let card = card()
            .child(labeled("Version", div().child(VERSION)))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(match st.task() {
                        Some(UpdateTask::Checking) => button("set-check-updates", None, "Checking…", Btn::Secondary),
                        Some(UpdateTask::Installing) => button("set-check-updates", None, "Installing…", Btn::Secondary),
                        None => button("set-check-updates", None, "Check for updates", Btn::Secondary)
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.check_for_updates(cx))),
                    })
                    .children(st.installable().map(|_| {
                        button("set-install-update", None, "Install update", Btn::Primary)
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.install_update(cx)))
                    })),
            )
            .children(st.status().cloned().map(|(ok, msg)| div().text_color(if ok { theme::ok() } else { theme::danger() }).child(msg)))
            .children(st.installable().map(|_| {
                div().text_xs().text_color(theme::dim()).child(
                    "Install update downloads it, closes OpenFormula, swaps the program and opens it again. \
                     Your customers, colors and settings are not touched.",
                )
            }));
        div().flex().flex_col().gap_4().child(card).child(
            div().text_xs().text_color(theme::dim()).child("OpenFormula also checks once each time it starts. A check never installs anything."),
        )
    }
}
