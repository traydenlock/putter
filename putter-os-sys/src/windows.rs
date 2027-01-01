use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::AsRawHandle;
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};

use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_INVALID_PARAMETER, GetLastError, HANDLE, WAIT_TIMEOUT,
};
use windows_sys::Win32::Globalization::GetUserDefaultLocaleName;
use windows_sys::Win32::Storage::FileSystem::{GetDiskFreeSpaceExW, SetFileTime};
use windows_sys::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole, GetConsoleWindow};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
    SetInformationJobObject,
};
use windows_sys::Win32::System::RemoteDesktop::{
    WTS_CURRENT_SERVER_HANDLE, WTS_CURRENT_SESSION, WTS_SESSIONSTATE_LOCK,
    WTS_SESSIONSTATE_UNLOCK, WTSFreeMemory, WTSINFOEXW, WTSQuerySessionInformationW,
    WTSSessionInfoEx,
};
use windows_sys::Win32::System::Threading::{
    CREATE_NO_WINDOW, GetCurrentProcess, OpenProcess, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE,
    TerminateProcess, WaitForSingleObject,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetKeyboardLayout;
use windows_sys::Win32::UI::WindowsAndMessaging::{ASFW_ANY, AllowSetForegroundWindow};

struct Process(HANDLE);

impl Process {
    fn open(pid: u32, access: u32) -> Option<Self> {
        // SAFETY: takes plain integers; a null result is checked.
        let handle = unsafe { OpenProcess(access, 0, pid) };
        (!handle.is_null()).then_some(Self(handle))
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        // SAFETY: the handle came from `OpenProcess` and is closed once.
        unsafe { CloseHandle(self.0) };
    }
}

/// Ends a process. False if it is gone or may not be ended.
#[must_use]
pub fn kill_process(pid: u32) -> bool {
    Process::open(pid, PROCESS_TERMINATE).is_some_and(|p| {
        // SAFETY: the handle is open and has the terminate right.
        unsafe { TerminateProcess(p.0, 1) != 0 }
    })
}

/// Whether a process runs. One that may not be looked at counts as running.
#[must_use]
pub fn process_exists(pid: u32) -> bool {
    match Process::open(pid, PROCESS_SYNCHRONIZE) {
        // SAFETY: the handle is open and has the synchronize right.
        Some(p) => unsafe { WaitForSingleObject(p.0, 0) == WAIT_TIMEOUT },
        // SAFETY: reads this thread's last error.
        None => unsafe { GetLastError() != ERROR_INVALID_PARAMETER },
    }
}

/// Makes the programs that this process starts from now on end with it, also
/// when it is ended from outside. False if Windows refuses.
pub fn end_children_with_this_process() -> bool {
    let limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION {
        BasicLimitInformation: windows_sys::Win32::System::JobObjects::JOBOBJECT_BASIC_LIMIT_INFORMATION {
            LimitFlags: JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
            ..Default::default()
        },
        ..Default::default()
    };
    let size = size_of_val(&limits) as u32;
    // SAFETY: a job without a name or attributes; a null result is checked.
    let job = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
    if job.is_null() {
        return false;
    }
    // SAFETY: `limits` is what this information class takes, and `size` is its
    // size. The job stays open on purpose: Windows closes it with the process,
    // which ends whatever is still in it.
    unsafe {
        SetInformationJobObject(job, JobObjectExtendedLimitInformation, (&raw const limits).cast(), size) != 0
            && AssignProcessToJobObject(job, GetCurrentProcess()) != 0
    }
}

/// Total and free bytes of the disk that holds `path`.
#[must_use]
pub fn disk_space(path: &Path) -> Option<(u64, u64)> {
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    let (mut free, mut total) = (0u64, 0u64);
    // SAFETY: `wide` ends with a zero and both outputs outlive the call.
    let ok = unsafe {
        GetDiskFreeSpaceExW(wide.as_ptr(), &raw mut free, &raw mut total, std::ptr::null_mut())
    };
    (ok != 0).then_some((total, free))
}

/// Sets a file's access and write times, given as Windows file times. Zero
/// or less leaves a time as it is.
///
/// # Errors
/// Returns the system's error if the times cannot be set.
pub fn set_file_times(file: &std::fs::File, access: i64, write: i64) -> std::io::Result<()> {
    use windows_sys::Win32::Foundation::FILETIME;
    let time = |t: i64| {
        (t > 0).then_some(FILETIME {
            dwLowDateTime: t as u32,
            dwHighDateTime: (t >> 32) as u32,
        })
    };
    let (access, write) = (time(access), time(write));
    let ptr = |t: &Option<FILETIME>| t.as_ref().map_or(std::ptr::null(), std::ptr::from_ref);
    // SAFETY: the handle is borrowed from an open file; each pointer is null
    // or points to a value that outlives the call.
    let ok = unsafe {
        SetFileTime(file.as_raw_handle().cast(), std::ptr::null(), ptr(&access), ptr(&write))
    };
    if ok == 0 { Err(std::io::Error::last_os_error()) } else { Ok(()) }
}

/// The language that the user chose in Windows, such as `de-DE`.
#[must_use]
pub fn user_locale() -> Option<String> {
    let mut buffer = [0u16; 85];
    // SAFETY: the buffer's length is passed along.
    let n = unsafe { GetUserDefaultLocaleName(buffer.as_mut_ptr(), buffer.len() as i32) };
    (n > 1).then(|| String::from_utf16_lossy(&buffer[..n as usize - 1]))
}

/// Connects a windowed program to the console it was started from, if any, so
/// that `--help` can print there.
pub fn attach_parent_console() {
    // SAFETY: takes a constant; failing leaves everything as it was.
    unsafe { AttachConsole(ATTACH_PARENT_PROCESS) };
}

/// Lets another running copy of this program bring its window to the front.
pub fn allow_others_to_front() {
    // SAFETY: takes a constant.
    unsafe { AllowSetForegroundWindow(ASFW_ANY) };
}

/// The language of the keyboard, such as `0x0407` for German.
#[must_use]
pub fn keyboard_layout() -> Option<u32> {
    // SAFETY: takes a thread id, where zero is this thread.
    let layout = unsafe { GetKeyboardLayout(0) } as usize as u32 & 0xffff;
    (layout != 0).then_some(layout)
}

/// Whether the user's session is locked. `None` when Windows does not say.
#[must_use]
pub fn screen_locked() -> Option<bool> {
    let mut data: *mut u16 = std::ptr::null_mut();
    let mut size = 0u32;
    // SAFETY: both outputs outlive the call; the data is freed below.
    let ok = unsafe {
        WTSQuerySessionInformationW(
            WTS_CURRENT_SERVER_HANDLE,
            WTS_CURRENT_SESSION,
            WTSSessionInfoEx,
            &raw mut data,
            &raw mut size,
        )
    };
    if ok == 0 || data.is_null() {
        return None;
    }
    let flags = (size as usize >= size_of::<WTSINFOEXW>()).then(|| {
        // SAFETY: Windows filled in a `WTSINFOEXW`, whose size was checked, and
        // level 1 is the only one there is.
        unsafe { (*data.cast::<WTSINFOEXW>()).Data.WTSInfoExLevel1.SessionFlags }
    });
    // SAFETY: the memory came from the call above and is freed once.
    unsafe { WTSFreeMemory(data.cast()) };
    match flags? as u32 {
        WTS_SESSIONSTATE_LOCK => Some(true),
        WTS_SESSIONSTATE_UNLOCK => Some(false),
        _ => None,
    }
}

/// Gives a windowed program an invisible console.
///
/// Each console program that a program without one starts (`ssh`, `bw`) gets a
/// console window of its own, which flashes up. Children of a program that has
/// a console share it. Windows makes an invisible console only for a new
/// process, so one is started and its console joined.
pub fn use_hidden_console() {
    // SAFETY: takes nothing and returns a handle that is only compared.
    if !unsafe { GetConsoleWindow() }.is_null() {
        return;
    }
    let helper = Command::new("cmd.exe")
        .args(["/d", "/q", "/k"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn();
    let Ok(mut helper) = helper else { return };
    // Its prompt shows that its console is up.
    if let Some(out) = helper.stdout.as_mut() {
        let _ = std::io::Read::read(out, &mut [0u8; 16]);
    }
    // SAFETY: takes a process id; failing leaves everything as it was.
    unsafe { AttachConsole(helper.id()) };
    let _ = helper.kill();
    let _ = helper.wait();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn processes_are_found_and_ended() {
        assert!(process_exists(std::process::id()));
        let mut child = Command::new("ping")
            .args(["-n", "30", "127.0.0.1"])
            .stdout(Stdio::null())
            .spawn()
            .expect("ping");
        assert!(process_exists(child.id()));
        assert!(kill_process(child.id()));
        assert!(!child.wait().expect("wait").success());
    }

    #[test]
    fn the_system_answers() {
        let (total, free) = disk_space(Path::new("C:\\")).expect("disk");
        assert!(total > 0 && free <= total);
        assert!(user_locale().is_some_and(|l| l.len() > 1));
        assert!(keyboard_layout().is_some());
        // A build machine may have no session to ask about.
        let _ = screen_locked();
    }
}
