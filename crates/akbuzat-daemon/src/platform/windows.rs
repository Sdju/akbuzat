use akbuzat_core::Result;
use std::{
    fs,
    io::{self, Write},
    os::windows::{
        fs::OpenOptionsExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::Path,
    ptr::null,
};
pub use tokio::net::{TcpListener as Listener, TcpStream as Stream};
use tokio::process::{Child, Command};
use windows_sys::Win32::{
    Security::Cryptography::{BCryptGenRandom, BCRYPT_USE_SYSTEM_PREFERRED_RNG},
    System::JobObjects::*,
};

pub fn lock(dir: &Path) -> Result<fs::File> {
    Ok(fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .share_mode(0)
        .open(dir.join("daemon.lock"))?)
}

pub async fn listeners(dir: &Path) -> Result<(Listener, Listener, String, String)> {
    let auth = Listener::bind("127.0.0.1:0").await?;
    let tabs = Listener::bind("127.0.0.1:0").await?;
    let mut bytes = [0u8; 32];
    if unsafe {
        BCryptGenRandom(
            std::ptr::null_mut(),
            bytes.as_mut_ptr(),
            32,
            BCRYPT_USE_SYSTEM_PREFERRED_RNG,
        )
    } != 0
    {
        return Err("cannot generate bridge secret".into());
    }
    use std::fmt::Write as _;
    let mut secret = String::with_capacity(64);
    for byte in bytes {
        write!(secret, "{byte:02x}")?;
    }
    fs::write(
        dir.join("tabs.token"),
        format!("{}\n{secret}", tabs.local_addr()?.port()),
    )?;
    let upstream = auth.local_addr()?.to_string();
    Ok((auth, tabs, upstream, secret))
}

pub fn cleanup(dir: &Path) {
    let _ = fs::remove_file(dir.join("tabs.token"));
}

pub fn connect(dir: &Path) -> Result<std::net::TcpStream> {
    let data = fs::read_to_string(dir.join("tabs.token"))?;
    let (port, token) = data.split_once('\n').ok_or("invalid bridge file")?;
    let mut stream =
        std::net::TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, port.parse::<u16>()?))?;
    stream.write_all(token.as_bytes())?;
    Ok(stream)
}

pub async fn shutdown() -> io::Result<()> {
    tokio::signal::ctrl_c().await
}

pub struct Group(OwnedHandle);

pub fn spawn(command: &mut Command) -> Result<(Child, Group)> {
    // A private, non-inheritable job closes when the daemon drops its last handle.
    let handle = unsafe { CreateJobObjectW(null(), null()) };
    if handle.is_null() {
        return Err(io::Error::last_os_error().into());
    }
    let job = unsafe { OwnedHandle::from_raw_handle(handle) };
    let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    if unsafe {
        SetInformationJobObject(
            handle,
            JobObjectExtendedLimitInformation,
            (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
            std::mem::size_of_val(&limits) as u32,
        )
    } == 0
    {
        return Err(io::Error::last_os_error().into());
    }
    let child = command.spawn()?;
    let process = child.raw_handle().ok_or("missing child handle")?;
    if unsafe { AssignProcessToJobObject(handle, process) } == 0 {
        return Err(io::Error::last_os_error().into());
    }
    Ok((child, Group(job)))
}

impl Group {
    pub async fn stop(self, child: &mut Child) {
        if unsafe { TerminateJobObject(self.0.as_raw_handle(), 1) } == 0 {
            let _ = child.start_kill();
        }
        let _ = child.wait().await;
    }
}
