//! Single local client at a time. No path or command is supplied by the peer.
use super::{Command, VERSION, View};
use std::{
    fs::File,
    io::{self, Read, Write},
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    ptr::{null, null_mut},
    thread::sleep,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::*,
    Security::{Authorization::*, *},
    Storage::FileSystem::*,
    System::{Pipes::*, RemoteDesktop::*, Threading::*},
};
pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}
fn last() -> io::Error {
    io::Error::last_os_error()
}
fn err() -> io::Error {
    io::Error::other("Local protocol error")
}
fn session() -> u32 {
    let mut n = 0;
    unsafe { ProcessIdToSessionId(GetCurrentProcessId(), &mut n) };
    n
}
fn pipe() -> Vec<u16> {
    wide(&format!(r"\\.\pipe\Lutetium-0.1-{}", session()))
}
fn handle(h: HANDLE) -> io::Result<OwnedHandle> {
    if h.is_null() || h == INVALID_HANDLE_VALUE {
        Err(last())
    } else {
        Ok(unsafe { OwnedHandle::from_raw_handle(h) })
    }
}
pub fn instance(role: &str) -> io::Result<(OwnedHandle, bool)> {
    let name = wide(&format!(r"Local\Lutetium-{role}"));
    unsafe {
        SetLastError(0);
        let h = CreateEventW(null(), 0, 0, name.as_ptr());
        let exists = GetLastError() == ERROR_ALREADY_EXISTS;
        Ok((handle(h)?, exists))
    }
}
const LIMIT: usize = 256 * 1024;
fn make_pipe() -> io::Result<File> {
    unsafe {
        let mut tok = null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut tok) == 0 {
            return Err(last());
        }
        let tok = handle(tok)?;
        let mut buf = [0usize; 128];
        let mut len = 0;
        if GetTokenInformation(
            tok.as_raw_handle(),
            TokenLogonSid,
            buf.as_mut_ptr().cast(),
            size_of_val(&buf) as u32,
            &mut len,
        ) == 0
        {
            return Err(last());
        }
        let group = &*buf.as_ptr().cast::<TOKEN_GROUPS>();
        if group.GroupCount == 0 {
            return Err(err());
        }
        let mut ptr = null_mut();
        if ConvertSidToStringSidW(group.Groups[0].Sid, &mut ptr) == 0 {
            return Err(last());
        }
        let mut n = 0;
        while *ptr.add(n) != 0 {
            n += 1;
        }
        let sid = String::from_utf16_lossy(std::slice::from_raw_parts(ptr, n));
        LocalFree(ptr.cast());
        let mut sa = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            ..Default::default()
        };
        if ConvertStringSecurityDescriptorToSecurityDescriptorW(
            wide(&format!("D:P(A;;0x0012019B;;;{sid})")).as_ptr(),
            SDDL_REVISION_1,
            &mut sa.lpSecurityDescriptor,
            null_mut(),
        ) == 0
        {
            return Err(last());
        }
        let file = handle(CreateNamedPipeW(
            pipe().as_ptr(),
            PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE,
            PIPE_REJECT_REMOTE_CLIENTS | PIPE_TYPE_BYTE,
            1,
            (LIMIT + 4) as u32,
            (LIMIT + 4) as u32,
            500,
            &sa,
        ));
        LocalFree(sa.lpSecurityDescriptor);
        file.map(File::from)
    }
}
fn read(f: &mut File, limit: usize) -> io::Result<Vec<u8>> {
    let start = Instant::now();
    loop {
        let mut available = 0;
        if unsafe {
            PeekNamedPipe(
                f.as_raw_handle(),
                null_mut(),
                0,
                null_mut(),
                &mut available,
                null_mut(),
            )
        } == 0
        {
            return Err(last());
        }
        if available as usize > limit + 4 {
            return Err(err());
        }
        if available >= 4 {
            let mut size = [0; 4];
            f.read_exact(&mut size)?;
            let n = u32::from_le_bytes(size) as usize;
            if n > limit || n + 4 != available as usize {
                return Err(err());
            }
            let mut data = vec![0; n];
            f.read_exact(&mut data)?;
            return Ok(data);
        }
        if start.elapsed() > Duration::from_secs(2) {
            return Err(err());
        }
        sleep(Duration::from_millis(4));
    }
}
fn write(f: &mut File, bytes: &[u8]) -> io::Result<()> {
    if bytes.len() > LIMIT {
        return Err(err());
    }
    let mut msg = (bytes.len() as u32).to_le_bytes().to_vec();
    msg.extend_from_slice(bytes);
    f.write_all(&msg)
}
pub fn request(cmd: &Command) -> io::Result<View> {
    let name = pipe();
    let mut f = unsafe {
        // Another client can win the single slot after WaitNamedPipe.
        // Retry only acquisition, never a command that might have been sent.
        let start = Instant::now();
        let h = loop {
            let opened = handle(CreateFileW(
                name.as_ptr(),
                FILE_READ_DATA | FILE_WRITE_DATA | SYNCHRONIZE,
                0,
                null(),
                OPEN_EXISTING,
                SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION,
                null_mut(),
            ));
            match opened {
                Err(err)
                    if err.raw_os_error() == Some(ERROR_PIPE_BUSY as i32)
                        && start.elapsed() < Duration::from_millis(500) =>
                {
                    WaitNamedPipeW(name.as_ptr(), 50);
                    sleep(Duration::from_millis(4));
                }
                result => break result?,
            }
        };
        let mut pid = 0;
        let mut sess = 0;
        if GetNamedPipeServerProcessId(h.as_raw_handle(), &mut pid) == 0
            || ProcessIdToSessionId(pid, &mut sess) == 0
            || sess != session()
        {
            return Err(err());
        }
        let proc = handle(OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid))?;
        let mut path = vec![0u16; 32768];
        let mut n = path.len() as u32;
        if QueryFullProcessImageNameW(proc.as_raw_handle(), 0, path.as_mut_ptr(), &mut n) == 0 {
            return Err(last());
        }
        let file = String::from_utf16_lossy(&path[..n as usize]);
        let expected = super::home().join("lutetium-engine.exe");
        // The pipe is local, but its owner must also be the engine installed
        // beside this GUI. A matching basename in another directory is not enough.
        if !file.eq_ignore_ascii_case(&expected.to_string_lossy())
            && std::fs::canonicalize(file)? != expected.canonicalize()?
        {
            return Err(err());
        }
        File::from(h)
    };
    write(&mut f, &serde_json::to_vec(&(VERSION, cmd))?)?;
    let v: View = serde_json::from_slice(&read(&mut f, LIMIT)?)?;
    if v.version != VERSION {
        return Err(err());
    }
    Ok(v)
}
pub fn serve(mut func: impl FnMut(Command) -> View) -> io::Result<()> {
    let mut f = make_pipe()?;
    loop {
        let h = f.as_raw_handle();
        unsafe {
            if ConnectNamedPipe(h, null_mut()) == 0 && GetLastError() != ERROR_PIPE_CONNECTED {
                DisconnectNamedPipe(h);
                continue;
            }
        }
        if let Ok(data) = read(&mut f, LIMIT)
            && let Ok((VERSION, cmd)) = serde_json::from_slice::<(u32, Command)>(&data)
        {
            let view = func(cmd);
            if write(&mut f, &serde_json::to_vec(&view)?).is_ok() {
                // Wait for the client to read and close. A stuck client has a deadline.
                let _ = read(&mut f, 4);
            }
        }
        unsafe {
            DisconnectNamedPipe(h);
        }
    }
}
