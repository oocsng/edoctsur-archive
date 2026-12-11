//! Windows ConPTY process wrapper.

#![cfg(windows)]

use std::collections::BTreeMap;
use std::ffi::c_void;
use std::io;
use std::mem::size_of;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::thread;

use async_channel::Receiver;
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::Storage::FileSystem::{ReadFile, WriteFile};
use windows::Win32::System::Console::{
    COORD, ClosePseudoConsole, CreatePseudoConsole, HPCON, PSEUDOCONSOLE_INHERIT_CURSOR,
    ResizePseudoConsole,
};
use windows::Win32::System::Pipes::CreatePipe;
use windows::Win32::System::Threading::{
    CREATE_UNICODE_ENVIRONMENT, CreateProcessW, DeleteProcThreadAttributeList,
    EXTENDED_STARTUPINFO_PRESENT, GetExitCodeProcess, INFINITE, InitializeProcThreadAttributeList,
    LPPROC_THREAD_ATTRIBUTE_LIST, PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE, PROCESS_INFORMATION,
    STARTF_USESTDHANDLES, STARTUPINFOEXW, TerminateProcess, UpdateProcThreadAttribute,
    WaitForSingleObject,
};
use windows::core::{PCWSTR, PWSTR};

use crate::profiles::Profile;

/// Events emitted by a running ConPTY process.
#[derive(Debug)]
pub enum PtyEvent {
    Output(Vec<u8>),
    Exited(Option<u32>),
}

/// Owned Win32 `HANDLE` that closes itself on drop and can cross thread boundaries.
struct OwnedHandle(HANDLE);

// SAFETY: Win32 kernel handles are process-wide and safe to send or share across threads.
unsafe impl Send for OwnedHandle {}
// SAFETY: Win32 kernel handles are safe to reference concurrently from Win32 API calls.
unsafe impl Sync for OwnedHandle {}

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: `self.0` is a valid owned handle closed once on drop.
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
}

/// Owned `HPCON` wrapper that can be moved to a background thread for `ClosePseudoConsole`.
struct SendHpcon(HPCON);

// SAFETY: `HPCON` is a kernel pseudoconsole handle safe to send to a closer thread.
unsafe impl Send for SendHpcon {}

struct HpconGuard(Option<HPCON>);

impl Drop for HpconGuard {
    fn drop(&mut self) {
        if let Some(hpc) = self.0.take() {
            // SAFETY: `hpc` was created by `CreatePseudoConsole` and not yet closed.
            unsafe {
                ClosePseudoConsole(hpc);
            }
        }
    }
}

struct AttrListGuard {
    list: LPPROC_THREAD_ATTRIBUTE_LIST,
    _backing: Vec<usize>,
}

impl Drop for AttrListGuard {
    fn drop(&mut self) {
        // SAFETY: `self.list` was initialized by `InitializeProcThreadAttributeList` into `_backing`.
        unsafe {
            DeleteProcThreadAttributeList(self.list);
        }
    }
}

/// A running ConPTY child process.
pub struct Pty {
    hpc: Arc<Mutex<Option<SendHpcon>>>,
    write_pipe: Mutex<Option<OwnedHandle>>,
    process: Arc<OwnedHandle>,
    pid: u32,
}

impl Pty {
    /// Spawn a shell attached to a new ConPTY of size `cols` x `rows`.
    pub fn spawn(
        profile: &Profile,
        cwd: &Path,
        cols: u16,
        rows: u16,
    ) -> io::Result<(Self, Receiver<PtyEvent>)> {
        Self::spawn_with_cursor(profile, cwd, cols, rows, None)
    }

    /// Spawn a process attached to a new ConPTY, optionally inheriting the terminal cursor
    /// (`PSEUDOCONSOLE_INHERIT_CURSOR`, 0-based `(col, row)`) so ConPTY does not clear or
    /// overwrite `initialText` (Code-OSS `terminalProcess.ts:170-171`).
    pub fn spawn_with_cursor(
        profile: &Profile,
        cwd: &Path,
        cols: u16,
        rows: u16,
        inherit_cursor: Option<(u16, u16)>,
    ) -> io::Result<(Self, Receiver<PtyEvent>)> {
        let mut pty_in_read = HANDLE::default();
        let mut pty_in_write = HANDLE::default();
        // SAFETY: Output pointers are valid local `HANDLE` variables.
        unsafe { CreatePipe(&mut pty_in_read, &mut pty_in_write, None, 0) }.map_err(win_err)?;
        let pty_in_read = OwnedHandle(pty_in_read);
        let pty_in_write = OwnedHandle(pty_in_write);

        let mut pty_out_read = HANDLE::default();
        let mut pty_out_write = HANDLE::default();
        // SAFETY: Output pointers are valid local `HANDLE` variables.
        unsafe { CreatePipe(&mut pty_out_read, &mut pty_out_write, None, 0) }.map_err(win_err)?;
        let pty_out_read = OwnedHandle(pty_out_read);
        let pty_out_write = OwnedHandle(pty_out_write);

        let flags = if let Some((col, row)) = inherit_cursor {
            // Answer ConPTY's initial DSR (`\x1b[6n`) upfront so `CreatePseudoConsole`
            // inherits the cursor immediately without blocking.
            let resp = format!("\x1b[{};{}R", row.saturating_add(1), col.saturating_add(1));
            let mut written = 0u32;
            // SAFETY: `pty_in_write` is a valid pipe handle and `resp` stays alive across the write.
            unsafe { WriteFile(pty_in_write.0, Some(resp.as_bytes()), Some(&mut written), None) }
                .map_err(win_err)?;
            PSEUDOCONSOLE_INHERIT_CURSOR
        } else {
            0
        };

        let size = clamp_coord(cols, rows);
        // SAFETY: Both pipe handles are valid anonymous pipes created above.
        let hpc = unsafe { CreatePseudoConsole(size, pty_in_read.0, pty_out_write.0, flags) }
            .map_err(win_err)?;
        let mut hpc_guard = HpconGuard(Some(hpc));

        let mut attr_size = 0usize;
        // SAFETY: First call queries the required byte size for a 1-entry attribute list.
        let _ = unsafe { InitializeProcThreadAttributeList(None, 1, None, &mut attr_size) };
        if attr_size == 0 {
            return Err(io::Error::last_os_error());
        }
        let mut backing = vec![0usize; attr_size.div_ceil(size_of::<usize>())];
        let attr_list = LPPROC_THREAD_ATTRIBUTE_LIST(backing.as_mut_ptr().cast());
        // SAFETY: `backing` is aligned and at least `attr_size` bytes long.
        unsafe { InitializeProcThreadAttributeList(Some(attr_list), 1, None, &mut attr_size) }
            .map_err(win_err)?;
        let attr_guard = AttrListGuard {
            list: attr_list,
            _backing: backing,
        };

        // SAFETY: `PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE` takes the `HPCON` value itself as `lpValue`.
        unsafe {
            UpdateProcThreadAttribute(
                attr_guard.list,
                0,
                PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE as usize,
                Some(hpc.0 as *const c_void),
                size_of::<HPCON>(),
                None,
                None,
            )
        }
        .map_err(win_err)?;

        let mut si = STARTUPINFOEXW::default();
        si.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
        // Prevent inheriting the parent's redirected stdio pipes so the child binds to ConPTY.
        si.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
        si.lpAttributeList = attr_guard.list;

        let mut cmd_line = build_command_line(&profile.path, &profile.args);
        let env_block = build_env_block(&profile.env);
        let cwd_wide: Vec<u16> = cwd.as_os_str().encode_wide().chain(Some(0)).collect();
        let mut pi = PROCESS_INFORMATION::default();

        // SAFETY: All wide buffers are NUL-terminated and live across the `CreateProcessW` call;
        // `si` has `cb = size_of::<STARTUPINFOEXW>()` and a valid attribute list.
        let create_res = unsafe {
            CreateProcessW(
                PCWSTR::null(),
                Some(PWSTR(cmd_line.as_mut_ptr())),
                None,
                None,
                false,
                EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT,
                Some(env_block.as_ptr().cast()),
                PCWSTR(cwd_wide.as_ptr()),
                &si.StartupInfo,
                &mut pi,
            )
        };
        drop(attr_guard);
        if let Err(err) = create_res {
            // Close the read pipe before `hpc_guard` calls `ClosePseudoConsole` so it cannot block.
            drop(pty_out_read);
            drop(pty_in_write);
            drop(pty_in_read);
            drop(pty_out_write);
            drop(hpc_guard);
            return Err(win_err(err));
        }

        // SAFETY: `pi.hThread` is a valid handle returned by `CreateProcessW` and is unused.
        unsafe {
            let _ = CloseHandle(pi.hThread);
        }
        // Close pseudoconsole-side pipe ends in this process so the reader sees EOF on exit.
        drop(pty_in_read);
        drop(pty_out_write);

        let hpc = Arc::new(Mutex::new(Some(SendHpcon(hpc_guard.0.take().expect("hpcon present")))));
        let process = Arc::new(OwnedHandle(pi.hProcess));
        let pid = pi.dwProcessId;
        let (tx, rx) = async_channel::unbounded();

        let tx_read = tx.clone();
        let mut strip_initial_dsr = inherit_cursor.is_some();
        let reader_handle = thread::Builder::new()
            .name("pty-reader".into())
            .spawn(move || {
                let out_read = pty_out_read;
                let mut buf = vec![0u8; 64 * 1024];
                let mut dsr_pending = Vec::new();
                loop {
                    let mut read = 0u32;
                    // SAFETY: `out_read` is owned exclusively by this thread and `buf` is valid.
                    let ok = unsafe { ReadFile(out_read.0, Some(&mut buf), Some(&mut read), None) };
                    if ok.is_err() || read == 0 {
                        if !dsr_pending.is_empty() {
                            let _ = tx_read.send_blocking(PtyEvent::Output(std::mem::take(&mut dsr_pending)));
                        }
                        break;
                    }
                    let slice = &buf[..read as usize];
                    if strip_initial_dsr {
                        // Consume the single `\x1b[6n` ConPTY emitted for `PSEUDOCONSOLE_INHERIT_CURSOR`
                        // (already answered before `CreatePseudoConsole`) so Screen won't echo a duplicate reply.
                        dsr_pending.extend_from_slice(slice);
                        const DSR: &[u8] = b"\x1b[6n";
                        if dsr_pending.len() < DSR.len() && DSR.starts_with(&dsr_pending) {
                            continue;
                        }
                        strip_initial_dsr = false;
                        if dsr_pending.starts_with(DSR) {
                            dsr_pending.drain(..DSR.len());
                        }
                        if !dsr_pending.is_empty() {
                            let _ = tx_read.send_blocking(PtyEvent::Output(std::mem::take(&mut dsr_pending)));
                        }
                    } else {
                        let _ = tx_read.send_blocking(PtyEvent::Output(slice.to_vec()));
                    }
                }
            })?;

        let proc_wait = Arc::clone(&process);
        let hpc_wait = Arc::clone(&hpc);
        thread::Builder::new()
            .name("pty-waiter".into())
            .spawn(move || {
                // SAFETY: `proc_wait` keeps the process handle valid for the wait and exit query.
                unsafe {
                    let _ = WaitForSingleObject(proc_wait.0, INFINITE);
                }
                let mut code = 0u32;
                // SAFETY: `proc_wait` is still valid and `code` is a valid out-pointer.
                let exit = unsafe { GetExitCodeProcess(proc_wait.0, &mut code) }
                    .ok()
                    .map(|()| code);
                // Close ConPTY while `pty-reader` is draining `pty_out_read` so ConPTY flushes
                // all buffered output and signals EOF, then join `pty-reader` before emitting `Exited`.
                if let Some(hpc) = hpc_wait.lock().ok().and_then(|mut g| g.take()) {
                    // SAFETY: `hpc` ownership was transferred exclusively here.
                    unsafe {
                        ClosePseudoConsole(hpc.0);
                    }
                }
                let _ = reader_handle.join();
                let _ = tx.send_blocking(PtyEvent::Exited(exit));
            })?;

        Ok((
            Self {
                hpc,
                write_pipe: Mutex::new(Some(pty_in_write)),
                process,
                pid,
            },
            rx,
        ))
    }

    /// Write all `bytes` to the child's input pipe.
    pub fn write(&self, bytes: &[u8]) -> io::Result<()> {
        let guard = self
            .write_pipe
            .lock()
            .map_err(|_| io::Error::other("pty write lock poisoned"))?;
        let Some(pipe) = guard.as_ref() else {
            return Err(io::Error::new(io::ErrorKind::BrokenPipe, "pty closed"));
        };
        let mut offset = 0;
        while offset < bytes.len() {
            let mut written = 0u32;
            // SAFETY: `pipe.0` is a valid write pipe handle locked for the duration of the write.
            unsafe { WriteFile(pipe.0, Some(&bytes[offset..]), Some(&mut written), None) }
                .map_err(win_err)?;
            if written == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::WriteZero,
                    "failed to write to pty",
                ));
            }
            offset += written as usize;
        }
        Ok(())
    }

    /// Resize the pseudoconsole, clamping dimensions below 1 to 1.
    pub fn resize(&self, cols: u16, rows: u16) -> io::Result<()> {
        let guard = self
            .hpc
            .lock()
            .map_err(|_| io::Error::other("pty resize lock poisoned"))?;
        let Some(hpc) = guard.as_ref() else {
            return Err(io::Error::new(io::ErrorKind::BrokenPipe, "pty closed"));
        };
        let size = clamp_coord(cols, rows);
        // SAFETY: `hpc.0` is live while held under `self.hpc`.
        unsafe { ResizePseudoConsole(hpc.0, size) }.map_err(win_err)
    }

    /// OS process ID of the spawned child.
    pub fn pid(&self) -> u32 {
        self.pid
    }

    /// Terminate the child process and close the pseudoconsole on a background thread.
    /// Idempotent and non-blocking.
    pub fn kill(&self) {
        let hpc = self.hpc.lock().ok().and_then(|mut g| g.take());
        let Some(hpc) = hpc else {
            return;
        };
        if let Ok(mut g) = self.write_pipe.lock() {
            g.take();
        }
        // SAFETY: `self.process` keeps the process handle valid even if it has already exited.
        unsafe {
            let _ = TerminateProcess(self.process.0, 1);
        }
        // `ClosePseudoConsole` can block until the reader thread drains output.
        let _ = thread::Builder::new().name("pty-close".into()).spawn(move || {
            let hpc = hpc;
            // SAFETY: `hpc` ownership was transferred exclusively to this closer thread.
            unsafe {
                ClosePseudoConsole(hpc.0);
            }
        });
    }
}

impl Drop for Pty {
    fn drop(&mut self) {
        self.kill();
    }
}

fn clamp_coord(cols: u16, rows: u16) -> COORD {
    COORD {
        X: cols.clamp(1, i16::MAX as u16) as i16,
        Y: rows.clamp(1, i16::MAX as u16) as i16,
    }
}

fn win_err(err: windows::core::Error) -> io::Error {
    let code = err.code().0 as u32;
    if (code >> 16) == 0x8007 {
        io::Error::from_raw_os_error((code & 0xFFFF) as i32)
    } else {
        io::Error::from_raw_os_error(code as i32)
    }
}

fn build_command_line(path: &Path, args: &[String]) -> Vec<u16> {
    let mut cmd = String::new();
    quote_arg(&path.to_string_lossy(), &mut cmd);
    for arg in args {
        cmd.push(' ');
        quote_arg(arg, &mut cmd);
    }
    cmd.encode_utf16().chain(Some(0)).collect()
}

fn quote_arg(arg: &str, out: &mut String) {
    if !arg.is_empty() && !arg.chars().any(|c| matches!(c, ' ' | '\t' | '"')) {
        out.push_str(arg);
        return;
    }
    out.push('"');
    let mut backslashes = 0usize;
    for ch in arg.chars() {
        match ch {
            '\\' => backslashes += 1,
            '"' => {
                for _ in 0..(backslashes * 2 + 1) {
                    out.push('\\');
                }
                out.push('"');
                backslashes = 0;
            }
            _ => {
                for _ in 0..backslashes {
                    out.push('\\');
                }
                out.push(ch);
                backslashes = 0;
            }
        }
    }
    for _ in 0..(backslashes * 2) {
        out.push('\\');
    }
    out.push('"');
}

fn build_env_block(overrides: &[(String, Option<String>)]) -> Vec<u16> {
    let mut vars: BTreeMap<String, (String, String)> = BTreeMap::new();
    for (k, v) in std::env::vars() {
        vars.insert(k.to_uppercase(), (k, v));
    }
    for (k, v) in overrides {
        let key = k.to_uppercase();
        match v {
            Some(val) => {
                vars.insert(key, (k.clone(), val.clone()));
            }
            None => {
                vars.remove(&key);
            }
        }
    }
    let mut block = Vec::new();
    for (_, (k, v)) in vars {
        block.extend(k.encode_utf16());
        block.push(b'=' as u16);
        block.extend(v.encode_utf16());
        block.push(0);
    }
    if block.is_empty() {
        block.push(0);
    }
    block.push(0);
    block
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::time::{Duration, Instant};

    use windows::Win32::Foundation::{STILL_ACTIVE, WAIT_OBJECT_0};
    use windows::Win32::System::Threading::{
        OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
    };

    use crate::Screen;

    fn cmd_profile(args: &[&str]) -> Profile {
        let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".to_string());
        Profile {
            name: "Command Prompt".to_string(),
            path: PathBuf::from(root).join(r"System32\cmd.exe"),
            args: args.iter().map(|s| (*s).to_string()).collect(),
            env: Vec::new(),
            icon: "terminal-cmd".to_string(),
            auto_detected: false,
        }
    }

    fn recv_timeout(rx: &Receiver<PtyEvent>, timeout: Duration) -> Option<PtyEvent> {
        let deadline = Instant::now() + timeout;
        loop {
            match rx.try_recv() {
                Ok(ev) => return Some(ev),
                Err(async_channel::TryRecvError::Closed) => return None,
                Err(async_channel::TryRecvError::Empty) => {
                    if Instant::now() >= deadline {
                        return None;
                    }
                    thread::sleep(Duration::from_millis(10));
                }
            }
        }
    }

    fn process_is_gone(pid: u32) -> bool {
        // SAFETY: `OpenProcess` with a numeric PID has no memory-safety preconditions.
        let Ok(handle) = (unsafe {
            OpenProcess(
                PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION,
                false,
                pid,
            )
        }) else {
            return true;
        };
        let handle = OwnedHandle(handle);
        // SAFETY: `handle.0` is a valid process handle owned by `handle`.
        if unsafe { WaitForSingleObject(handle.0, 0) } == WAIT_OBJECT_0 {
            return true;
        }
        let mut code = 0u32;
        // SAFETY: `handle.0` is valid and `code` is a valid out-pointer.
        if unsafe { GetExitCodeProcess(handle.0, &mut code) }.is_ok() {
            return code != STILL_ACTIVE.0 as u32;
        }
        false
    }

    #[test]
    fn echo_round_trip() {
        let cwd = std::env::temp_dir();
        let (pty, rx) = Pty::spawn(&cmd_profile(&["/d", "/q", "/k"]), &cwd, 80, 24).unwrap();
        pty.write(b"echo hi-there\r").unwrap();

        let mut screen = Screen::new(80, 24, 100);
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut found = false;
        while Instant::now() < deadline {
            let rem = deadline.saturating_duration_since(Instant::now());
            let Some(ev) = recv_timeout(&rx, rem) else {
                break;
            };
            if let PtyEvent::Output(bytes) = ev {
                screen.advance(&bytes);
                let total = screen.scrollback_len() + usize::from(screen.rows());
                for i in 0..total {
                    let line: String = screen.line(i).iter().map(|c| c.text()).collect();
                    if line.trim() == "hi-there" {
                        found = true;
                        break;
                    }
                }
                if found {
                    break;
                }
            }
        }
        pty.kill();
        assert!(found, "expected 'hi-there' on its own line within 5s");
    }

    #[test]
    fn exit_code() {
        let cwd = std::env::temp_dir();
        let (_pty, rx) =
            Pty::spawn(&cmd_profile(&["/d", "/c", "exit 3"]), &cwd, 80, 24).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut code = None;
        while Instant::now() < deadline {
            let rem = deadline.saturating_duration_since(Instant::now());
            let Some(ev) = recv_timeout(&rx, rem) else {
                break;
            };
            if let PtyEvent::Exited(c) = ev {
                code = c;
                break;
            }
        }
        assert_eq!(code, Some(3));
    }

    #[test]
    fn kill_leaves_no_process() {
        let cwd = std::env::temp_dir();
        let (pty, _rx) = Pty::spawn(&cmd_profile(&["/d", "/k"]), &cwd, 80, 24).unwrap();
        let pid = pty.pid();

        let start = Instant::now();
        pty.kill();
        let elapsed = start.elapsed();
        assert!(
            elapsed < Duration::from_millis(100),
            "kill() took {elapsed:?}, expected < 100ms"
        );
        // Second call is idempotent.
        pty.kill();

        let deadline = Instant::now() + Duration::from_secs(5);
        while !process_is_gone(pid) && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(20));
        }
        assert!(process_is_gone(pid), "pid {pid} still running after 5s");
    }

    #[test]
    fn resize_zero_is_clamped() {
        let cwd = std::env::temp_dir();
        let (pty, _rx) = Pty::spawn(&cmd_profile(&["/d", "/k"]), &cwd, 80, 24).unwrap();
        assert!(pty.resize(0, 0).is_ok());
        pty.kill();
    }

    #[test]
    fn git_bash_shell_integration_live_pty() {
        let profiles = crate::windows_profiles(
            None,
            &|k| std::env::var(k).ok(),
            &|p| p.exists(),
            &crate::fs_read_dir_names,
            &[],
        );
        let Some(git_bash) = profiles.into_iter().find(|p| p.name == "Git Bash") else {
            // Git Bash not installed on this machine; skip.
            return;
        };
        let scripts_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/terminal");
        let injected = crate::inject_shell_integration(&git_bash, &scripts_dir, true)
            .expect("Git Bash should be injected");
        let cwd = std::env::temp_dir();
        let (pty, rx) = Pty::spawn(&injected.profile, &cwd, 100, 24).unwrap();
        let mut screen = Screen::new(100, 24, 100);
        screen.set_nonce(Some(injected.nonce));

        // Wait for initial prompt (OSC 633;B).
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut got_prompt = false;
        while Instant::now() < deadline {
            let rem = deadline.saturating_duration_since(Instant::now());
            let Some(ev) = recv_timeout(&rx, rem.min(Duration::from_millis(100))) else {
                continue;
            };
            if let PtyEvent::Output(bytes) = ev {
                screen.advance(&bytes);
                if screen.command_detection().seen_shell_integration
                    && screen.command_detection().current.command_start_marker.is_some()
                {
                    got_prompt = true;
                    break;
                }
            }
        }
        assert!(got_prompt, "expected Git Bash shell integration prompt (OSC 633;B) within 10s");

        // Run a command and wait for OSC 633;D;0 with trusted command line.
        pty.write(b"echo si-ok\r").unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut detected = false;
        while Instant::now() < deadline {
            let rem = deadline.saturating_duration_since(Instant::now());
            let Some(ev) = recv_timeout(&rx, rem.min(Duration::from_millis(100))) else {
                continue;
            };
            if let PtyEvent::Output(bytes) = ev {
                screen.advance(&bytes);
                if screen
                    .command_detection()
                    .commands
                    .iter()
                    .any(|c| c.command_line == "echo si-ok" && c.exit_code == Some(0) && c.is_trusted)
                {
                    detected = true;
                    break;
                }
            }
        }
        pty.kill();
        assert!(detected, "expected trusted 'echo si-ok' command with exit 0");
    }
}
