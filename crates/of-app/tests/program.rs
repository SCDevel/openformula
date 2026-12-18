//! Checks on the built `openformula` program itself.

use std::process::Command;

const EXE: &str = env!("CARGO_BIN_EXE_openformula");

/// The installer reads the version through a pipe.
#[test]
fn version_is_printed_to_a_pipe() {
    let out = Command::new(EXE).arg("--version").output().unwrap();
    assert!(out.status.success());
    assert_eq!(String::from_utf8(out.stdout).unwrap().trim_end(), concat!("openformula ", env!("CARGO_PKG_VERSION")));
}

/// A console program would open a terminal behind the window.
#[cfg(windows)]
#[test]
fn is_a_gui_program() {
    const IMAGE_SUBSYSTEM_WINDOWS_GUI: u16 = 2;
    let exe = std::fs::read(EXE).unwrap();
    let pe = u32::from_le_bytes(exe[0x3c..0x40].try_into().unwrap()) as usize;
    assert_eq!(&exe[pe..pe + 4], b"PE\0\0");
    // Signature (4) and file header (20), then Subsystem at offset 68 of the optional header.
    let at = pe + 24 + 68;
    assert_eq!(u16::from_le_bytes([exe[at], exe[at + 1]]), IMAGE_SUBSYSTEM_WINDOWS_GUI);
}
