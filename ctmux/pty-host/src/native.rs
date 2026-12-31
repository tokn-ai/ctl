//! The only Win32 boundary. A received integer is never converted directly
//! into an owned handle. `DuplicateHandle` creates a fresh local handle first.
#![allow(unsafe_code)]
use crate::{command::Launch, invalid};
use std::{
  fs::File,
  io,
  mem::size_of,
  os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
  ptr,
};
use windows_sys::Win32::{
  Foundation::{DUPLICATE_SAME_ACCESS, DuplicateHandle, INVALID_HANDLE_VALUE, WAIT_OBJECT_0},
  Storage::FileSystem::{FILE_TYPE_DISK, FILE_TYPE_PIPE, GetFileType},
  System::{
    Console::{
      COORD, ClosePseudoConsole, CreatePseudoConsole, HPCON, PSEUDOCONSOLE_INHERIT_CURSOR,
      ResizePseudoConsole,
    },
    IO::CancelSynchronousIo,
    Pipes::GetNamedPipeServerProcessId,
    SystemInformation::GetTickCount64,
    Threading::{
      CREATE_UNICODE_ENVIRONMENT, CreateProcessW, DeleteProcThreadAttributeList,
      EXTENDED_STARTUPINFO_PRESENT, GetCurrentProcess, GetExitCodeProcess, GetProcessId, INFINITE,
      InitializeProcThreadAttributeList, OpenProcess, PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE,
      PROCESS_DUP_HANDLE, PROCESS_INFORMATION, STARTF_USESTDHANDLES, STARTUPINFOEXW,
      UpdateProcThreadAttribute, WaitForSingleObject,
    },
  },
};

fn check(result: i32) -> io::Result<()> {
  if result == 0 {
    Err(io::Error::last_os_error())
  } else {
    Ok(())
  }
}

fn hresult(result: i32) -> io::Result<()> {
  if result < 0 {
    Err(io::Error::from_raw_os_error(result))
  } else {
    Ok(())
  }
}

fn coord(columns: u16, rows: u16) -> io::Result<COORD> {
  let dimension = |value| {
    i16::try_from(value)
      .ok()
      .filter(|&n| n > 0)
      .ok_or_else(|| invalid("invalid console dimensions"))
  };
  Ok(COORD {
    X: dimension(columns)?,
    Y: dimension(rows)?,
  })
}

pub(super) struct Console(HPCON);

impl Console {
  pub fn new(
    columns: u16,
    rows: u16,
    input: &impl AsRawHandle,
    output: &impl AsRawHandle,
  ) -> io::Result<Self> {
    // Match portable-pty's cursor handshake, resize and Win32 input modes.
    const RESIZE_QUIRK: u32 = 2;
    const WIN32_INPUT_MODE: u32 = 4;
    let flags = PSEUDOCONSOLE_INHERIT_CURSOR | RESIZE_QUIRK | WIN32_INPUT_MODE;
    let size = coord(columns, rows)?;
    let mut console = 0;
    // SAFETY: the pipe endpoints are borrowed through creation. On success
    // the pseudoconsole has retained its own references to both endpoints.
    hresult(unsafe {
      CreatePseudoConsole(
        size,
        input.as_raw_handle(),
        output.as_raw_handle(),
        flags,
        &raw mut console,
      )
    })?;
    Ok(Self(console))
  }

  pub fn resize(&self, columns: u16, rows: u16) -> io::Result<()> {
    let size = coord(columns, rows)?;
    // SAFETY: the host owns this live console for the duration of the call.
    hresult(unsafe { ResizePseudoConsole(self.0, size) })
  }

  pub fn spawn(&self, mut command: Launch) -> io::Result<OwnedHandle> {
    fn terminate(value: &mut Vec<u16>) -> io::Result<()> {
      if value.is_empty() || value.contains(&0) {
        return Err(invalid("invalid process launch string"));
      }
      value.push(0);
      Ok(())
    }
    terminate(&mut command.exe)?;
    terminate(&mut command.arguments)?;
    if let Some(directory) = &mut command.directory {
      terminate(directory)?;
    }
    if command.environment.last() != Some(&0) {
      command.environment.push(0);
    }
    command.environment.push(0);

    let mut bytes = 0;
    // SAFETY: sizing query with the documented null list and one attribute.
    unsafe { InitializeProcThreadAttributeList(ptr::null_mut(), 1, 0, &raw mut bytes) };
    if bytes == 0 {
      return Err(io::Error::last_os_error());
    }
    let mut storage = vec![0_usize; bytes.div_ceil(size_of::<usize>())];
    let list = storage.as_mut_ptr().cast();
    // SAFETY: pointer-aligned storage of the requested size remains alive
    // until DeleteProcThreadAttributeList below.
    check(unsafe { InitializeProcThreadAttributeList(list, 1, 0, &raw mut bytes) })?;
    // SAFETY: this attribute takes the HPCON value itself. Both the list
    // and the console outlive CreateProcessW.
    let result = check(unsafe {
      UpdateProcThreadAttribute(
        list,
        0,
        PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE as usize,
        self.0 as *const _,
        size_of::<HPCON>(),
        ptr::null_mut(),
        ptr::null(),
      )
    })
    .and_then(|()| {
      let mut startup = STARTUPINFOEXW {
        lpAttributeList: list,
        ..Default::default()
      };
      startup.StartupInfo.cb = u32::try_from(size_of::<STARTUPINFOEXW>()).expect("startup size");
      // Never leak the controller protocol pipes as the shell's stdio.
      startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
      startup.StartupInfo.hStdInput = INVALID_HANDLE_VALUE;
      startup.StartupInfo.hStdOutput = INVALID_HANDLE_VALUE;
      startup.StartupInfo.hStdError = INVALID_HANDLE_VALUE;
      let mut process = PROCESS_INFORMATION::default();
      // SAFETY: all UTF-16 buffers have explicit terminators, the command
      // line is writable, and the environment has a double terminator.
      check(unsafe {
        CreateProcessW(
          command.exe.as_ptr(),
          command.arguments.as_mut_ptr(),
          ptr::null(),
          ptr::null(),
          0,
          EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT,
          command.environment.as_ptr().cast(),
          command.directory.as_ref().map_or(ptr::null(), Vec::as_ptr),
          &raw const startup.StartupInfo,
          &raw mut process,
        )
      })?;
      // SAFETY: successful creation transfers these two unique handles.
      unsafe {
        drop(OwnedHandle::from_raw_handle(process.hThread));
        Ok(OwnedHandle::from_raw_handle(process.hProcess))
      }
    });
    // SAFETY: this initialized list is used only by the calls above.
    unsafe { DeleteProcThreadAttributeList(list) };
    result
  }
}

impl Drop for Console {
  fn drop(&mut self) {
    // SAFETY: this is the unique owner. No controller holds an HPCON.
    unsafe { ClosePseudoConsole(self.0) };
  }
}

pub(super) fn sender(pid: u32) -> io::Result<OwnedHandle> {
  let mut server_pid = 0;
  // SAFETY: stdin is the anonymous bootstrap pipe created by the old daemon.
  check(unsafe { GetNamedPipeServerProcessId(io::stdin().as_raw_handle(), &raw mut server_pid) })?;
  if pid == 0 || pid == std::process::id() || server_pid != pid {
    return Err(invalid("unexpected handoff pipe owner"));
  }
  handle_source(pid)
}

pub(super) fn handle_source(pid: u32) -> io::Result<OwnedHandle> {
  // SAFETY: request only the rights needed to copy handles from this source.
  let process = unsafe { OpenProcess(PROCESS_DUP_HANDLE, 0, pid) };
  if process.is_null() {
    return Err(io::Error::last_os_error());
  }
  // SAFETY: successful OpenProcess gives the caller a new handle.
  Ok(unsafe { OwnedHandle::from_raw_handle(process) })
}

pub(super) fn duplicate(source: &OwnedHandle, value: usize) -> io::Result<OwnedHandle> {
  if value == 0 || value > i32::MAX as usize {
    return Err(invalid("invalid handoff handle"));
  }
  let mut result = ptr::null_mut();
  // SAFETY: value is a handle number in the source process only. Windows
  // validates it. No handle is inherited or closed in the source process.
  check(unsafe {
    DuplicateHandle(
      source.as_raw_handle(),
      value as *mut _,
      GetCurrentProcess(),
      &raw mut result,
      0,
      0,
      DUPLICATE_SAME_ACCESS,
    )
  })?;
  // SAFETY: only a fresh, successfully duplicated local handle is adopted.
  Ok(unsafe { OwnedHandle::from_raw_handle(result) })
}

pub(super) fn pipe(source: &OwnedHandle, value: usize) -> io::Result<File> {
  file(source, value, FILE_TYPE_PIPE)
}

pub(super) fn disk(source: &OwnedHandle, value: usize) -> io::Result<File> {
  file(source, value, FILE_TYPE_DISK)
}

fn file(source: &OwnedHandle, value: usize, expected: u32) -> io::Result<File> {
  let handle = duplicate(source, value)?;
  // SAFETY: GetFileType only borrows the new handle.
  if unsafe { GetFileType(handle.as_raw_handle()) } != expected {
    return Err(invalid("wrong file type in handoff"));
  }
  Ok(handle.into())
}

pub(super) fn pid(process: &OwnedHandle) -> io::Result<u32> {
  // SAFETY: the borrowed handle stays open through the call.
  let pid = unsafe { GetProcessId(process.as_raw_handle()) };
  if pid == 0 {
    Err(io::Error::last_os_error())
  } else {
    Ok(pid)
  }
}

pub(super) fn wait(process: &OwnedHandle) -> io::Result<u32> {
  let mut code = 0;
  // SAFETY: the process stays open through the wait and exit code query.
  unsafe {
    if WaitForSingleObject(process.as_raw_handle(), INFINITE) != WAIT_OBJECT_0 {
      return Err(io::Error::last_os_error());
    }
    check(GetExitCodeProcess(process.as_raw_handle(), &raw mut code))?;
  }
  Ok(code)
}

pub(super) fn cancel(thread: &OwnedHandle) {
  // SAFETY: a duplicate of the reader thread handle stays open. The request
  // may race completion, so the caller always waits for an explicit park.
  unsafe { CancelSynchronousIo(thread.as_raw_handle()) };
}

pub(super) fn uptime_ms() -> u64 {
  // SAFETY: no arguments or resources.
  unsafe { GetTickCount64() }
}

/// Create an additional owner-only Windows pipe instance for the successor
/// daemon. This is called by the daemon, outside the PTY host control loop.
/// An outstanding Tokio accept belongs to the original completion port and
/// cannot be transferred to the new runtime.
///
/// # Errors
/// Returns a name, security descriptor, or pipe instance creation error.
pub fn successor_pipe(path: &std::path::Path) -> io::Result<OwnedHandle> {
  use interprocess::os::windows::security_descriptor::{
    AsSecurityDescriptorExt as _, SecurityDescriptor,
  };
  use widestring::{U16CString, u16cstr};
  use windows_sys::Win32::{
    Security::SECURITY_ATTRIBUTES,
    Storage::FileSystem::{FILE_FLAG_OVERLAPPED, PIPE_ACCESS_DUPLEX},
    System::Pipes::{CreateNamedPipeW, PIPE_REJECT_REMOTE_CLIENTS, PIPE_UNLIMITED_INSTANCES},
  };
  let name = U16CString::from_os_str(path.as_os_str()).map_err(io::Error::other)?;
  let descriptor = SecurityDescriptor::deserialize(u16cstr!("D:P(A;;GA;;;OW)"))?;
  let mut security = SECURITY_ATTRIBUTES {
    nLength: u32::try_from(size_of::<SECURITY_ATTRIBUTES>()).map_err(io::Error::other)?,
    ..Default::default()
  };
  descriptor.write_to_security_attributes(&mut security);
  // SAFETY: the name, descriptor and attributes stay live through creation.
  // Match interprocess's duplex byte-stream options without the exclusive
  // first-instance flag. The parent still owns the original two instances.
  let pipe = unsafe {
    CreateNamedPipeW(
      name.as_ptr(),
      PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED,
      PIPE_REJECT_REMOTE_CLIENTS,
      PIPE_UNLIMITED_INSTANCES,
      512,
      512,
      0,
      &raw const security,
    )
  };
  if pipe == INVALID_HANDLE_VALUE {
    return Err(io::Error::last_os_error());
  }
  // SAFETY: successful creation returned an owned server handle.
  Ok(unsafe { OwnedHandle::from_raw_handle(pipe) })
}
