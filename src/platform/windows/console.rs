//! The terminal the program was started from. The exe is a windowed program (GUI subsystem), so no console window
//! opens beside it when it is double-clicked, and it has no terminal of its own. Started from a terminal, it borrows
//! that one, so `--list-themes`, error messages and the test hooks still print there.
#![allow(unsafe_code)]

use windows::Win32::System::Console::{
    ATTACH_PARENT_PROCESS, AttachConsole, GetStdHandle, STD_ERROR_HANDLE, STD_HANDLE, STD_OUTPUT_HANDLE,
};

/// True when this standard handle goes nowhere (no console, no file, no pipe).
fn missing(which: STD_HANDLE) -> bool {
    // SAFETY: GetStdHandle only reads one of this process's standard handles; a missing one is an `Err`.
    unsafe { GetStdHandle(which) }.is_err()
}

/// Borrows the parent's terminal when neither standard output nor standard error goes anywhere yet. Output that is
/// already going to a file or a pipe (a redirect, `cargo run`) is left alone. Without a parent terminal (started from
/// Explorer, a shortcut or Start with Windows) this does nothing.
pub fn use_parent_terminal() {
    if missing(STD_OUTPUT_HANDLE) && missing(STD_ERROR_HANDLE) {
        // SAFETY: AttachConsole takes a process id (here: the parent) and only changes which console this process
        // uses. It fails harmlessly when the parent has no console; the failure means "no terminal", so it is ignored.
        let _ = unsafe { AttachConsole(ATTACH_PARENT_PROCESS) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output_that_already_goes_somewhere_is_left_alone() {
        // The test runner's output goes to cargo (a pipe or a console), so this must change nothing.
        // SAFETY: as in `missing`.
        let before = unsafe { GetStdHandle(STD_OUTPUT_HANDLE) }.ok();
        use_parent_terminal();
        // SAFETY: as in `missing`.
        let after = unsafe { GetStdHandle(STD_OUTPUT_HANDLE) }.ok();
        assert_eq!(before, after);
    }
}
