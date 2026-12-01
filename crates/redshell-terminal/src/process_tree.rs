//! "Is a program running in this shell?" on Windows, which has no
//! foreground process group: the shell counts as busy while it has child
//! processes. The decision is pure over a process snapshot so it is tested
//! on every platform; only [`snapshot`] talks to Win32.

/// One process of a snapshot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ProcessEntry {
    pub pid: u32,
    pub parent: u32,
    /// Executable file name, e.g. `pwsh.exe`.
    pub exe: String,
}

/// Console hosts that belong to the console itself, not to the user.
const CONSOLE_HOSTS: [&str; 2] = ["conhost.exe", "OpenConsole.exe"];

/// Clients whose programs run elsewhere (the WSL VM, a remote host), so
/// they never show up as Windows child processes.
const OPAQUE_CLIENTS: [&str; 2] = ["wsl.exe", "ssh.exe"];

/// `true` when the shell `shell` has a child program. A sole child with the
/// shell's own executable name is the real shell behind a launcher (Git for
/// Windows' `bin\bash.exe` starts `usr\bin\bash.exe`), so its children
/// decide instead. A shell run through an [`OPAQUE_CLIENTS`] entry cannot
/// be inspected and counts as busy.
pub(crate) fn has_child_program(shell: u32, processes: &[ProcessEntry]) -> bool {
    let mut pid = shell;
    // Each step goes one level down; the bound guards against cycles from
    // reused process ids.
    for _ in 0..=processes.len() {
        let exe = processes.iter().find(|p| p.pid == pid).map(|p| p.exe.as_str());
        if exe.is_some_and(|e| OPAQUE_CLIENTS.iter().any(|c| c.eq_ignore_ascii_case(e))) {
            return true;
        }
        let mut children = processes.iter().filter(|p| {
            p.parent == pid && p.pid != pid && !CONSOLE_HOSTS.iter().any(|h| h.eq_ignore_ascii_case(&p.exe))
        });
        match (children.next(), children.next()) {
            (None, _) => return false,
            (Some(only), None) if exe.is_some_and(|e| e.eq_ignore_ascii_case(&only.exe)) => pid = only.pid,
            _ => return true,
        }
    }
    true
}

/// Every process on the system (one Toolhelp32 snapshot).
#[cfg(windows)]
pub(crate) fn snapshot() -> std::io::Result<Vec<ProcessEntry>> {
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
    };

    // SAFETY: the snapshot handle is checked and closed exactly once, and
    // `entry` is a properly sized PROCESSENTRY32W as the API requires.
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap == INVALID_HANDLE_VALUE {
            return Err(std::io::Error::last_os_error());
        }
        let mut entry = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut out = Vec::new();
        let mut more = Process32FirstW(snap, &mut entry) != 0;
        while more {
            let name = &entry.szExeFile;
            let len = name.iter().position(|&c| c == 0).unwrap_or(name.len());
            out.push(ProcessEntry {
                pid: entry.th32ProcessID,
                parent: entry.th32ParentProcessID,
                exe: String::from_utf16_lossy(&name[..len]),
            });
            more = Process32NextW(snap, &mut entry) != 0;
        }
        CloseHandle(snap);
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(pid: u32, parent: u32, exe: &str) -> ProcessEntry {
        ProcessEntry { pid, parent, exe: exe.into() }
    }

    #[test]
    fn idle_shell_is_not_busy() {
        let procs = [p(1, 0, "redshell.exe"), p(2, 1, "OpenConsole.exe"), p(3, 1, "pwsh.exe")];
        assert!(!has_child_program(3, &procs));
    }

    #[test]
    fn a_child_program_makes_it_busy() {
        let procs = [p(3, 1, "pwsh.exe"), p(4, 3, "python.exe")];
        assert!(has_child_program(3, &procs));
    }

    #[test]
    fn console_hosts_are_ignored() {
        let procs = [p(3, 1, "cmd.exe"), p(4, 3, "conhost.exe"), p(5, 3, "openconsole.exe")];
        assert!(!has_child_program(3, &procs));
    }

    #[test]
    fn launcher_shims_are_looked_through() {
        let idle = [p(3, 1, "bash.exe"), p(4, 3, "bash.exe")];
        assert!(!has_child_program(3, &idle));
        let busy = [p(3, 1, "bash.exe"), p(4, 3, "bash.exe"), p(5, 4, "vim.exe")];
        assert!(has_child_program(3, &busy));
        // A nested shell of another kind is a program in its own right.
        assert!(has_child_program(3, &[p(3, 1, "pwsh.exe"), p(4, 3, "cmd.exe")]));
    }

    #[test]
    fn clients_of_other_machines_count_as_busy() {
        assert!(has_child_program(3, &[p(3, 1, "wsl.exe"), p(4, 3, "conhost.exe")]));
        assert!(has_child_program(3, &[p(3, 1, "SSH.EXE")]));
    }

    #[test]
    fn reused_ids_do_not_loop() {
        let procs = [p(3, 4, "bash.exe"), p(4, 3, "bash.exe")];
        assert!(has_child_program(3, &procs));
    }
}
