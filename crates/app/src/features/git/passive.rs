//! Only automatic inventories have these budgets. Explicit reads and actions
//! continue to use the ordinary Git runners.

use std::io::Read as _;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

use super::Folder;

/// A complete result, including Git's exit code. No result on a launch,
/// transport or budget failure: callers must not try another diff then.
pub(super) fn passive_git(cwd: &Folder, args: &[&str]) -> Option<(i32, String)> {
    if cwd.is_remote() {
        let out = super::on_machine(cwd, &[], args, None).ok()?;
        return (!out.truncated).then_some((out.code?, out.stdout));
    }
    let mut command = crate::features::backend::git(cwd, &[]);
    capture(command.args(args), Duration::from_secs(5), 16 * 1024 * 1024)
}

fn capture(command: &mut Command, timeout: Duration, limit: usize) -> Option<(i32, String)> {
    let deadline = Instant::now() + timeout;
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt as _;
        command.process_group(0);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        use windows::Win32::System::Threading::{CREATE_NO_WINDOW, CREATE_SUSPENDED};
        command.creation_flags((CREATE_NO_WINDOW | CREATE_SUSPENDED).0);
    }
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    #[cfg(windows)]
    let result = pi_rpc::child_job(&child).ok().and_then(|_job| {
        resume(&child)?;
        collect(&mut child, deadline, limit)
    });
    #[cfg(unix)]
    let result = collect(&mut child, deadline, limit);
    let Some((status, bytes)) = result else {
        pi_rpc::kill_tree(&mut child);
        return None;
    };
    // Already reaped, even on signal death: never signal a reused PID.
    Some((status.code()?, String::from_utf8_lossy(&bytes).into_owned()))
}

fn collect(child: &mut Child, deadline: Instant, limit: usize) -> Option<(ExitStatus, Vec<u8>)> {
    // Don't reap the leader until EOF: a descendant can inherit the pipe,
    // and the process group must still be ours if that read times out.
    let stdout = child.stdout.take()?;
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::Builder::new()
        .spawn(move || {
            let mut bytes = Vec::new();
            if stdout
                .take(limit as u64 + 1)
                .read_to_end(&mut bytes)
                .is_ok()
                && bytes.len() <= limit
            {
                let _ = tx.send(bytes);
            }
        })
        .ok()?;
    let bytes = rx
        .recv_timeout(deadline.checked_duration_since(Instant::now())?)
        .ok()?;
    loop {
        let left = deadline.checked_duration_since(Instant::now())?;
        if let Some(status) = child.try_wait().ok()? {
            return Some((status, bytes));
        }
        std::thread::sleep(left.min(Duration::from_millis(10)));
    }
}

/// `Command` keeps the process handle but closes the initial thread handle.
/// Find that thread while the process is still suspended, now in its job.
#[cfg(windows)]
fn resume(child: &Child) -> Option<()> {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
    };
    use windows::Win32::System::Threading::{
        GetProcessIdOfThread, OpenThread, ResumeThread, THREAD_QUERY_LIMITED_INFORMATION,
        THREAD_SUSPEND_RESUME,
    };

    let mut entry = THREADENTRY32 {
        dwSize: size_of::<THREADENTRY32>() as u32,
        ..Default::default()
    };
    // SAFETY: entry advertises its actual size; both handles are closed
    // after their last use, including on enumeration or resume failure.
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0).ok()?;
        let mut found = Thread32First(snapshot, &mut entry).is_ok();
        while found && entry.th32OwnerProcessID != child.id() {
            found = Thread32Next(snapshot, &mut entry).is_ok();
        }
        let _ = CloseHandle(snapshot);
        if !found {
            return None;
        }
        let access = THREAD_SUSPEND_RESUME | THREAD_QUERY_LIMITED_INFORMATION;
        let thread = OpenThread(access, false, entry.th32ThreadID).ok()?;
        let resumed = GetProcessIdOfThread(thread) == child.id() && ResumeThread(thread) == 1;
        let _ = CloseHandle(thread);
        resumed.then_some(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shell(windows: &str, unix: &str) -> Command {
        if cfg!(windows) {
            let mut cmd = pi_rpc::command("cmd");
            cmd.args(["/d", "/c", windows]);
            cmd
        } else {
            let mut cmd = pi_rpc::command("sh");
            cmd.args(["-c", unix]);
            cmd
        }
    }

    #[test]
    fn accepts_exact_limit_and_preserves_exit_code() {
        let mut cmd = shell("echo hello", "printf 'hello\\r\\n'");
        assert_eq!(
            capture(&mut cmd, Duration::from_secs(5), 7),
            Some((0, "hello\r\n".into()))
        );
        let mut cmd = shell("exit /b 1", "exit 1");
        assert_eq!(
            capture(&mut cmd, Duration::from_secs(5), 7),
            Some((1, String::new()))
        );
    }

    #[test]
    fn overflow_rejects_the_entire_output() {
        let mut cmd = shell("echo hello", "printf 'hello\\r\\n'");
        assert_eq!(capture(&mut cmd, Duration::from_secs(5), 6), None);
    }

    #[test]
    fn deadline_includes_waiting_for_descendants_holding_stdout() {
        let mut cmd = shell("start /b ping -n 6 127.0.0.1", "sleep 5 &");
        let start = Instant::now();
        assert_eq!(capture(&mut cmd, Duration::from_millis(500), 4096), None);
        assert!(start.elapsed() < Duration::from_secs(4));
    }
}
