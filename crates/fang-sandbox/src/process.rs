//! Starts page processes and takes their rights away.
//!
//! A program needs rights while Windows loads it, so there are two tokens. The process itself
//! has one that can open nothing at all. Only the first thread starts with a second one that
//! can still read system files; [`lock_down`] gives that up before anything from the web
//! arrives. Both belong to an AppContainer.

use std::collections::hash_map::RandomState;
use std::ffi::c_void;
use std::fs::File;
use std::hash::BuildHasher;
use std::io;
use std::mem::{offset_of, size_of, size_of_val, zeroed};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::{
    DuplicateHandle, HANDLE, HANDLE_FLAG_INHERIT, SetHandleInformation,
};
use windows_sys::Win32::Security::{
    CreateRestrictedToken, DISABLE_MAX_PRIVILEGE, DuplicateTokenEx, GetTokenInformation,
    RevertToSelf, SECURITY_CAPABILITIES, SID_AND_ATTRIBUTES, SecurityImpersonation,
    TOKEN_ALL_ACCESS, TOKEN_GROUPS, TOKEN_IMPERSONATE, TOKEN_INFORMATION_CLASS, TOKEN_QUERY,
    TOKEN_USER, TokenGroups, TokenImpersonation, TokenUser,
};
use windows_sys::Win32::System::Diagnostics::Debug::{ReadProcessMemory, WriteProcessMemory};
use windows_sys::Win32::System::JobObjects::{
    CreateJobObjectW, JOB_OBJECT_LIMIT_ACTIVE_PROCESS, JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION,
    JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOB_OBJECT_LIMIT_PROCESS_MEMORY,
    JOBOBJECT_BASIC_UI_RESTRICTIONS, JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOBOBJECTINFOCLASS,
    JobObjectBasicUIRestrictions, JobObjectExtendedLimitInformation, SetInformationJobObject,
    TerminateJobObject,
};
use windows_sys::Win32::System::Pipes::CreatePipe;
use windows_sys::Win32::System::ProcessStatus::{
    GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX2,
};
use windows_sys::Win32::System::Threading::{
    CREATE_SUSPENDED, CREATE_UNICODE_ENVIRONMENT, CreateProcessAsUserW, CreateProcessW,
    DETACHED_PROCESS, DeleteProcThreadAttributeList, EXTENDED_STARTUPINFO_PRESENT,
    GetCurrentProcess, GetProcessId, InitializeProcThreadAttributeList,
    LPPROC_THREAD_ATTRIBUTE_LIST, OpenProcessToken, PROCESS_INFORMATION, ResumeThread,
    STARTUPINFOEXW, SetThreadToken, UpdateProcThreadAttribute,
};

/// A page that needs more is broken or an attack. It ends, and the window goes on.
const MAX_MEMORY: usize = 1 << 30;
const PIPE_BUFFER: u32 = 64 << 10;

/// All `JOB_OBJECT_UILIMIT_*`: no clipboard, no windows of others, no shutdown, no settings.
const ALL_UI_LIMITS: u32 = 0xff;

/// Attributes of `UpdateProcThreadAttribute`: the number from `PROC_THREAD_ATTRIBUTE_NUM`
/// and the flag for an input.
const HANDLES: usize = 0x2_0002;
const MITIGATIONS: usize = 0x2_0007;
const JOBS: usize = 0x2_000d;
const CHILDREN: usize = 0x2_000e;

/// `PROCESS_CREATION_MITIGATION_POLICY_*_ALWAYS_ON` of WinBase.h. They cannot be turned off
/// again by the process itself.
const MITIGATION: [u64; 2] = [
    1 // Data is never executed,
    | 1 << 2 // and exception handlers cannot be replaced.
    | 1 << 8 // Addresses are random, so an attacker does not know where code is.
    | 1 << 16
    | 1 << 20
    | 1 << 12 // A damaged heap ends the process.
    | 1 << 24 // So does the use of a wrong handle.
    | 1 << 28 // No window system: its kernel code had many holes, and it holds the clipboard.
    | 1 << 32 // No keyboard layouts, hooks and similar DLLs of other programs.
    | 1 << 36 // Memory can never become code.
    | 1 << 40 // Indirect calls in system DLLs must go to real functions.
    | 1 << 44 // Only DLLs signed by Microsoft; we have none of our own.
    | 1 << 48 // Windows must not parse fonts of the page.
    | 1 << 52 // No DLLs from other computers,
    | 1 << 56 // none from places that a restricted program could write to,
    | 1 << 60, // and System32 comes first.
    1 << 12 // The main DLLs cannot be swapped in memory.
    | 1 << 16 // Protects against leaks through the branch predictor (Spectre)
    | 1 << 24 // and through stores that are guessed too early.
    | 1 << 28 // Return addresses are checked by the processor, where it can.
    | 1 << 56, // No control codes for file systems.
];

// Documented in securityappcontainer.h, but missing in windows-sys.
#[link(name = "kernelbase", kind = "raw-dylib")]
unsafe extern "system" {
    fn CreateAppContainerToken(
        token: HANDLE,
        capabilities: *const SECURITY_CAPABILITIES,
        out: *mut HANDLE,
    ) -> i32;
}

#[link(name = "ntdll", kind = "raw-dylib")]
unsafe extern "system" {
    fn NtQueryInformationProcess(
        process: HANDLE,
        class: i32,
        out: *mut c_void,
        length: u32,
        returned: *mut u32,
    ) -> i32;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// Without rights.
    Locked,
    /// With all rights of the person. Only for developers, for example to use a debugger.
    Open,
}

/// A page process. It ends when this is dropped, also if the browser process crashes.
pub struct Process {
    process: OwnedHandle,
    job: OwnedHandle,
}

pub struct Started {
    pub process: Process,
    pub to: File,
    pub from: File,
}

fn check(ok: i32, what: &str) -> io::Result<()> {
    if ok != 0 {
        return Ok(());
    }
    let error = io::Error::last_os_error();
    Err(io::Error::new(error.kind(), format!("{what}: {error}")))
}

/// Calls a function that returns a new handle through a pointer.
fn handle(what: &str, make: impl FnOnce(*mut HANDLE) -> i32) -> io::Result<OwnedHandle> {
    let mut handle = null_mut();
    check(make(&mut handle), what)?;
    // SAFETY: the function succeeded, so this is a new handle that nothing else owns.
    Ok(unsafe { OwnedHandle::from_raw_handle(handle) })
}

/// A pipe as (read end, write end). Neither is inherited.
fn pipe() -> io::Result<(OwnedHandle, OwnedHandle)> {
    let mut write = None;
    let read = handle("pipe", |read| {
        let mut end = null_mut();
        // SAFETY: both pointers are valid.
        let ok = unsafe { CreatePipe(read, &mut end, null(), PIPE_BUFFER) };
        if ok != 0 {
            // SAFETY: a new handle that nothing else owns.
            write = Some(unsafe { OwnedHandle::from_raw_handle(end) });
        }
        ok
    })?;
    Ok((read, write.ok_or(io::ErrorKind::Other)?))
}

/// The restrictions that end with the job, and the limit of RAM.
fn job() -> io::Result<OwnedHandle> {
    let job = handle("job", |job| {
        // SAFETY: no attributes and no name are allowed.
        unsafe { *job = CreateJobObjectW(null(), null()) };
        i32::from(unsafe { !(*job).is_null() })
    })?;
    // SAFETY: a plain structure for which zero means no limit.
    let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { zeroed() };
    limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
        | JOB_OBJECT_LIMIT_ACTIVE_PROCESS
        | JOB_OBJECT_LIMIT_PROCESS_MEMORY
        | JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION;
    limits.BasicLimitInformation.ActiveProcessLimit = 1;
    limits.ProcessMemoryLimit = MAX_MEMORY;
    set_job(&job, JobObjectExtendedLimitInformation, &limits)?;
    let ui = JOBOBJECT_BASIC_UI_RESTRICTIONS {
        UIRestrictionsClass: ALL_UI_LIMITS,
    };
    set_job(&job, JobObjectBasicUIRestrictions, &ui)?;
    Ok(job)
}

fn set_job<T>(job: &OwnedHandle, class: JOBOBJECTINFOCLASS, value: &T) -> io::Result<()> {
    let size = size_of::<T>() as u32;
    // SAFETY: the callers pass the structure that belongs to the class.
    let ok = unsafe {
        SetInformationJobObject(job.as_raw_handle(), class, (&raw const *value).cast(), size)
    };
    check(ok, "job limits")
}

/// Reads a structure of variable size. `u64` gives it the right alignment.
fn token_information(token: &OwnedHandle, class: TOKEN_INFORMATION_CLASS) -> io::Result<Vec<u64>> {
    let mut size = 0;
    // SAFETY: with no buffer it only tells the size.
    unsafe { GetTokenInformation(token.as_raw_handle(), class, null_mut(), 0, &mut size) };
    let mut data = vec![0u64; (size as usize).div_ceil(8)];
    let room = data.as_mut_ptr().cast();
    // SAFETY: the buffer has the size that was asked for.
    let ok = unsafe { GetTokenInformation(token.as_raw_handle(), class, room, size, &mut size) };
    check(ok, "token information")?;
    Ok(data)
}

/// The binary form of `S-1-{authority}-{parts}`.
fn sid(authority: u8, parts: &[u32]) -> Vec<u32> {
    let mut sid = vec![
        u32::from_le_bytes([1, parts.len() as u8, 0, 0]),
        u32::from_le_bytes([0, 0, 0, authority]),
    ];
    sid.extend(parts);
    sid
}

struct Tokens {
    /// For the process: opens nothing.
    process: OwnedHandle,
    /// For the first thread until [`lock_down`]: reads system files.
    start: OwnedHandle,
}

fn tokens() -> io::Result<Tokens> {
    let own = handle("own token", |out| {
        // SAFETY: the pseudo handle of the own process is always valid.
        unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_ALL_ACCESS, out) }
    })?;
    // Every group and the person, except the integrity level.
    let (groups, user) = (
        token_information(&own, TokenGroups)?,
        token_information(&own, TokenUser)?,
    );
    const INTEGRITY: u32 = 0x20;
    // SAFETY: Windows filled the buffers with these structures. The pointers inside them stay
    // valid as long as the buffers, until the end of this function.
    let everyone: Vec<SID_AND_ATTRIBUTES> = unsafe {
        let count = (*groups.as_ptr().cast::<TOKEN_GROUPS>()).GroupCount as usize;
        let first = groups
            .as_ptr()
            .cast::<u8>()
            .add(offset_of!(TOKEN_GROUPS, Groups));
        let user = (*user.as_ptr().cast::<TOKEN_USER>()).User;
        std::slice::from_raw_parts(first.cast::<SID_AND_ATTRIBUTES>(), count)
            .iter()
            .filter(|group| group.Attributes & INTEGRITY == 0)
            .chain([&user])
            .map(|group| SID_AND_ATTRIBUTES {
                Sid: group.Sid,
                Attributes: 0,
            })
            .collect()
    };
    let restrict = |refused: &[SID_AND_ATTRIBUTES], needed: &[SID_AND_ATTRIBUTES]| {
        handle("restricted token", |out| {
            // SAFETY: the lists are valid, and Windows copies them.
            unsafe {
                CreateRestrictedToken(
                    own.as_raw_handle(),
                    DISABLE_MAX_PRIVILEGE,
                    refused.len() as u32,
                    refused.as_ptr(),
                    0,
                    null(),
                    needed.len() as u32,
                    needed.as_ptr(),
                    out,
                )
            }
        })
    };
    // Nothing on a computer is open to S-1-0-0, "nobody", and that is what this token needs.
    let mut nobody = sid(0, &[0]);
    let nobody = SID_AND_ATTRIBUTES {
        Sid: nobody.as_mut_ptr().cast(),
        Attributes: 0,
    };
    let nothing = restrict(&everyone, &[nobody])?;
    // The same rights as before. It has to be a restricted token as well, or Windows refuses
    // to use it in a process with a restricted one.
    let same = restrict(&[], &everyone)?;

    // A new AppContainer for every process, so that they cannot reach each other. A container
    // with a registered profile would leave a folder that pages could write to. No
    // capabilities means no network.
    let random = RandomState::new();
    let mut container = vec![2];
    container.extend((0..7).map(|index| random.hash_one(index) as u32));
    let mut container = sid(15, &container);
    let capabilities = SECURITY_CAPABILITIES {
        AppContainerSid: container.as_mut_ptr().cast(),
        Capabilities: null_mut(),
        CapabilityCount: 0,
        Reserved: 0,
    };
    let contained = |token: &OwnedHandle| {
        handle("app container", |out| {
            // SAFETY: the structure and the SID in it live until the end of the function.
            unsafe { CreateAppContainerToken(token.as_raw_handle(), &capabilities, out) }
        })
    };
    let (process, same) = (contained(&nothing)?, contained(&same)?);
    let start = handle("first token", |out| {
        // SAFETY: the token is valid and has all rights.
        unsafe {
            DuplicateTokenEx(
                same.as_raw_handle(),
                TOKEN_IMPERSONATE | TOKEN_QUERY,
                null(),
                SecurityImpersonation,
                TokenImpersonation,
                out,
            )
        }
    })?;
    Ok(Tokens { process, start })
}

/// A list for `STARTUPINFOEXW`. It keeps pointers to the values, so they must live as long.
struct Attributes(Vec<u64>);

impl Attributes {
    fn new(count: u32) -> io::Result<Self> {
        let mut size = 0;
        // SAFETY: without a list it only tells the size.
        unsafe { InitializeProcThreadAttributeList(null_mut(), count, 0, &mut size) };
        let mut list = Self(vec![0; size.div_ceil(8)]);
        // SAFETY: the buffer has the size that was asked for.
        let ok = unsafe { InitializeProcThreadAttributeList(list.pointer(), count, 0, &mut size) };
        if ok == 0 {
            // Dropping would free a list that was never made.
            std::mem::forget(list);
            return Err(io::Error::last_os_error());
        }
        Ok(list)
    }

    fn pointer(&mut self) -> LPPROC_THREAD_ATTRIBUTE_LIST {
        self.0.as_mut_ptr().cast()
    }

    fn set<T>(&mut self, attribute: usize, value: &T) -> io::Result<()> {
        // SAFETY: the callers keep `value` alive until the process is started.
        let ok = unsafe {
            UpdateProcThreadAttribute(
                self.pointer(),
                0,
                attribute,
                (&raw const *value).cast(),
                size_of_val(value),
                null_mut(),
                null(),
            )
        };
        check(ok, "process attribute")
    }
}

impl Drop for Attributes {
    fn drop(&mut self) {
        // SAFETY: made in `new`.
        unsafe { DeleteProcThreadAttributeList(self.pointer()) };
    }
}

fn windows_folder() -> PathBuf {
    std::env::var_os("SystemRoot")
        .unwrap_or_else(|| "C:\\Windows".into())
        .into()
}

fn wide(text: impl AsRef<std::ffi::OsStr>) -> Vec<u16> {
    text.as_ref().encode_wide().chain([0]).collect()
}

/// Starts `exe` as a page process. `arguments` must not need quotes; the two numbers for
/// [`pipes`] are added at the end.
pub fn start(exe: &Path, arguments: &str, mode: Mode) -> io::Result<Started> {
    let ((page_reads, to), (from, page_writes)) = (pipe()?, pipe()?);
    let inherited = [page_reads.as_raw_handle(), page_writes.as_raw_handle()];
    for end in inherited {
        // SAFETY: the handle is valid.
        let ok = unsafe { SetHandleInformation(end, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT) };
        check(ok, "pipe")?;
    }
    let job = job()?;
    let jobs = [job.as_raw_handle()];
    let no_children = 1u32;
    let tokens = match mode {
        Mode::Locked => Some(tokens()?),
        Mode::Open => None,
    };

    let mut attributes = Attributes::new(4)?;
    // Without this list, everything that is open for inheriting would go along.
    attributes.set(HANDLES, &inherited)?;
    // In the job from the first moment, not only after the start.
    attributes.set(JOBS, &jobs)?;
    if tokens.is_some() {
        attributes.set(MITIGATIONS, &MITIGATION)?;
        attributes.set(CHILDREN, &no_children)?;
    }
    // SAFETY: plain structures for which zero means nothing.
    let (mut info, mut made): (STARTUPINFOEXW, PROCESS_INFORMATION) = unsafe { zeroed() };
    info.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
    info.lpAttributeList = attributes.pointer();

    let [read, write] = inherited.map(|end| end as usize);
    let mut command = wide(format!("fang {arguments} {read} {write}"));
    // The own variables contain the name of the person, and other things that no page
    // should be able to read.
    let windows = windows_folder();
    let mut variables = std::ffi::OsString::from("SystemRoot=");
    variables.push(&windows);
    let mut variables = wide(variables);
    variables.push(0);
    let (exe, folder) = (wide(exe), wide(windows.join("System32")));
    let flags = CREATE_SUSPENDED
        | CREATE_UNICODE_ENVIRONMENT
        | DETACHED_PROCESS
        | EXTENDED_STARTUPINFO_PRESENT;
    let environment = variables.as_ptr().cast();
    // SAFETY: all texts end with zero, and everything that `info` points to is still alive.
    let ok = unsafe {
        match &tokens {
            Some(tokens) => CreateProcessAsUserW(
                tokens.process.as_raw_handle(),
                exe.as_ptr(),
                command.as_mut_ptr(),
                null(),
                null(),
                1,
                flags,
                environment,
                folder.as_ptr(),
                &info.StartupInfo,
                &mut made,
            ),
            None => CreateProcessW(
                exe.as_ptr(),
                command.as_mut_ptr(),
                null(),
                null(),
                1,
                flags,
                environment,
                folder.as_ptr(),
                &info.StartupInfo,
                &mut made,
            ),
        }
    };
    check(ok, "page process")?;
    // SAFETY: two new handles that nothing else owns.
    let (process, thread) = unsafe {
        (
            OwnedHandle::from_raw_handle(made.hProcess),
            OwnedHandle::from_raw_handle(made.hThread),
        )
    };
    // From here on, an error drops the job and with it the suspended process.
    if let Some(tokens) = &tokens {
        load_on_one_thread(&process)?;
        let thread = thread.as_raw_handle();
        // SAFETY: both handles are valid.
        check(
            unsafe { SetThreadToken(&thread, tokens.start.as_raw_handle()) },
            "first token",
        )?;
    }
    // SAFETY: the handle is valid.
    if unsafe { ResumeThread(thread.as_raw_handle()) } == u32::MAX {
        return Err(io::Error::last_os_error());
    }
    Ok(Started {
        process: Process { process, job },
        to: to.into(),
        from: from.into(),
    })
}

/// Windows loads DLLs on several threads. Only the first thread can read them, so without
/// this about one start in three fails on a busy computer.
///
/// The setting is a field of the start parameters that has been at this place since Windows
/// 10 1607. It has no official description, so it is only changed while it has its normal
/// value. The restrictions do not depend on it.
fn load_on_one_thread(process: &OwnedHandle) -> io::Result<()> {
    const PARAMETERS_IN_PEB: usize = 0x20;
    const LOADER_THREADS: usize = 0x40c;
    let process = process.as_raw_handle();
    let mut basic = [0usize; 6];
    let size = size_of_val(&basic) as u32;
    // SAFETY: class 0 fills a structure of six pointers; the second is the address of the PEB.
    let status = unsafe {
        NtQueryInformationProcess(process, 0, basic.as_mut_ptr().cast(), size, null_mut())
    };
    if status < 0 {
        return Err(io::Error::other(format!(
            "process information: {status:#x}"
        )));
    }
    let (mut parameters, mut threads) = (0usize, u32::MAX);
    // SAFETY: these only use the memory of the other process, and fail if it is not there.
    unsafe {
        let at = basic[1] + PARAMETERS_IN_PEB;
        let out = (&raw mut parameters).cast();
        check(
            ReadProcessMemory(process, at as _, out, size_of::<usize>(), null_mut()),
            "start parameters",
        )?;
        let at = parameters + LOADER_THREADS;
        let out = (&raw mut threads).cast();
        check(
            ReadProcessMemory(process, at as _, out, 4, null_mut()),
            "start parameters",
        )?;
        if threads == 0 {
            let one = 1u32;
            check(
                WriteProcessMemory(process, at as _, (&raw const one).cast(), 4, null_mut()),
                "start parameters",
            )?;
        }
    }
    Ok(())
}

impl Process {
    pub fn id(&self) -> u32 {
        // SAFETY: the handle is valid.
        unsafe { GetProcessId(self.process.as_raw_handle()) }
    }

    /// Ends the process now, also if it hangs.
    pub fn stop(&self) {
        // SAFETY: the handle is valid. It can only fail if the process has already ended.
        unsafe { TerminateJobObject(self.job.as_raw_handle(), 1) };
    }
}

/// RAM in bytes that only a page process uses, or this one, as in the task manager. Shared
/// pixels are not part of it.
pub fn memory(of: Option<&Process>) -> Option<u64> {
    let mut counters = PROCESS_MEMORY_COUNTERS_EX2 {
        cb: size_of::<PROCESS_MEMORY_COUNTERS_EX2>() as u32,
        ..Default::default()
    };
    let (place, size) = ((&raw mut counters).cast(), counters.cb);
    // SAFETY: the handle is valid. Windows writes at most `size` bytes, which is the size of the
    // structure. The short structure is the start of the long one, and the size says which one
    // it is.
    let done = unsafe {
        let process = of.map_or(GetCurrentProcess(), |of| of.process.as_raw_handle());
        GetProcessMemoryInfo(process, place, size)
    };
    // Windows versions before 2023 do not know this structure.
    (done != 0).then_some(counters.PrivateWorkingSetSize as u64)
}

/// Makes a handle for a page process, or for this one, with only the rights in `access`.
pub(crate) fn give(to: Option<&Process>, own: &OwnedHandle, access: u32) -> io::Result<u64> {
    let mut given = null_mut();
    // SAFETY: all handles are valid. The new one belongs to the process `to`.
    let ok = unsafe {
        let current = GetCurrentProcess();
        let to = to.map_or(current, |to| to.process.as_raw_handle());
        DuplicateHandle(current, own.as_raw_handle(), to, &mut given, access, 0, 0)
    };
    check(ok, "shared memory")?;
    Ok(given as u64)
}

/// The pipes of a page process, from the last two arguments that [`start`] gave it.
pub fn pipes(read: &str, write: &str) -> Option<(File, File)> {
    // SAFETY: `start` made these handles for this process, and this is called once. Wrong
    // numbers can only come from a person who starts a page process by hand, and then
    // reading and writing fail.
    let file = |text: &str| {
        let handle = text.parse::<usize>().ok().filter(|handle| *handle != 0)?;
        Some(unsafe { File::from_raw_handle(handle as *mut c_void) })
    };
    Some((file(read)?, file(write)?))
}

/// Gives up the last rights of a page process, for good. Everything that has to be opened must
/// be open before, and other threads must start after it. Fails if rights are left.
pub fn lock_down() -> io::Result<()> {
    // The source of random numbers is a device that cannot be opened later.
    let _ = RandomState::new();
    // SAFETY: only changes the token of this thread.
    check(unsafe { RevertToSelf() }, "lock down")?;
    // Every program can read this file. Trust nothing and look.
    let readable = windows_folder().join("System32").join("kernel32.dll");
    match File::open(readable) {
        Err(error) if error.kind() == io::ErrorKind::PermissionDenied => Ok(()),
        _ => Err(io::Error::other("the page process still has rights")),
    }
}
