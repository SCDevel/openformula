//! Windows console use. `openformula.exe` is a GUI program, so it starts without a console and
//! never creates one. To print, it borrows the console of the terminal that started it, if any,
//! and lets go of it right after: staying attached would keep that terminal window open.

use std::ffi::c_void;
use std::fs::{File, OpenOptions};
use std::os::windows::io::AsRawHandle;
use std::panic::PanicHookInfo;
use std::ptr::null_mut;

type Handle = *mut c_void;

const ATTACH_PARENT_PROCESS: u32 = u32::MAX;
const STD_OUTPUT_HANDLE: u32 = -11i32 as u32;
const STD_ERROR_HANDLE: u32 = -12i32 as u32;
const FILE_TYPE_UNKNOWN: u32 = 0;
const FILE_TYPE_DISK: u32 = 1;
const FILE_TYPE_PIPE: u32 = 3;
const MB_ICONERROR: u32 = 0x10;
const MB_SETFOREGROUND: u32 = 0x1_0000;

#[link(name = "kernel32")]
extern "system" {
    fn AttachConsole(process_id: u32) -> i32;
    fn FreeConsole() -> i32;
    fn GetConsoleMode(console: Handle, mode: *mut u32) -> i32;
    fn GetFileType(file: Handle) -> u32;
    fn GetStdHandle(which: u32) -> Handle;
    fn SetStdHandle(which: u32, handle: Handle) -> i32;
}

#[link(name = "user32")]
extern "system" {
    fn MessageBoxW(owner: Handle, text: *const u16, caption: *const u16, kind: u32) -> i32;
}

/// The parent's console, borrowed until this is dropped.
struct ParentConsole {
    attached: bool,
    /// Standard handles to put back.
    replaced: Vec<(u32, Handle)>,
    /// Keeps the handles given to stdout and stderr open.
    _out: Option<File>,
}

impl ParentConsole {
    /// Output that already goes somewhere (`> file`, `| more`, the installer's pipe) is left alone.
    fn attach() -> Self {
        // Looked at first, because attaching may fill in the standard handles itself.
        let before = [STD_OUTPUT_HANDLE, STD_ERROR_HANDLE].map(|which| {
            let handle = unsafe { GetStdHandle(which) };
            (which, handle, unsafe { GetFileType(handle) } != FILE_TYPE_UNKNOWN)
        });
        let attached = unsafe { AttachConsole(ATTACH_PARENT_PROCESS) } != 0;
        let out = attached.then(|| OpenOptions::new().read(true).write(true).open("CONOUT$").ok()).flatten();
        let mut replaced = Vec::new();
        for (which, handle, in_use) in before {
            let new = match &out {
                Some(out) if !in_use => out.as_raw_handle(),
                _ => handle,
            };
            unsafe { SetStdHandle(which, new) };
            replaced.push((which, handle));
        }
        Self { attached, replaced, _out: out }
    }
}

impl Drop for ParentConsole {
    fn drop(&mut self) {
        for &(which, handle) in &self.replaced {
            unsafe { SetStdHandle(which, handle) };
        }
        if self.attached {
            unsafe { FreeConsole() };
        }
    }
}

/// Run `print` with stdout and stderr on the parent's console, if there is one.
pub fn with_parent_console<T>(print: impl FnOnce() -> T) -> T {
    let _console = ParentConsole::attach();
    print()
}

/// Whether someone can read stderr: a console, a file or a pipe, but not `NUL` or nothing.
fn stderr_is_read() -> bool {
    let handle = unsafe { GetStdHandle(STD_ERROR_HANDLE) };
    let mut mode = 0;
    matches!(unsafe { GetFileType(handle) }, FILE_TYPE_DISK | FILE_TYPE_PIPE)
        || unsafe { GetConsoleMode(handle, &mut mode) } != 0
}

/// Report a fatal error on the main thread (GPUI's startup failures are panics) on the parent's
/// console, or in a message box when there is none.
pub fn report_fatal_errors() {
    let main_thread = std::thread::current().id();
    let print = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info: &PanicHookInfo| {
        if std::thread::current().id() != main_thread {
            return print(info);
        }
        let printed = with_parent_console(|| {
            print(info);
            stderr_is_read()
        });
        if !printed {
            error_box(format!("OpenFormula had to close.\n\n{info}"));
        }
    }));
}

/// Shown from its own thread, so its message loop does not call back into the failed window.
fn error_box(text: String) {
    let shown = std::thread::Builder::new().spawn(move || {
        let wide = |s: &str| s.encode_utf16().filter(|&c| c != 0).chain([0]).collect::<Vec<u16>>();
        let (text, caption) = (wide(&text), wide("OpenFormula"));
        unsafe { MessageBoxW(null_mut(), text.as_ptr(), caption.as_ptr(), MB_ICONERROR | MB_SETFOREGROUND) };
    });
    if let Ok(thread) = shown {
        let _ = thread.join();
    }
}
