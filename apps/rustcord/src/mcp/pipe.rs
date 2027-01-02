//! The way from an AI app's side to the RustCord window: a named pipe on
//! Windows, a Unix socket elsewhere. It never touches the network, and only
//! programs of the same user can open it. One JSON message per line, both ways.

use std::io;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::sync::mpsc;

/// The longest line either side takes (a picture of the window is the
/// biggest thing that goes through).
const LONGEST_LINE: u64 = 32 << 20;

/// What tells this RustCord's pipe from another's (a test window has its own
/// settings folder, and so its own pipe).
fn tag() -> String {
    use sha2::{Digest, Sha256};
    let folder = crate::paths::config_dir().unwrap_or_default();
    let folder = folder.to_string_lossy();
    let folder = if cfg!(windows) { folder.to_lowercase() } else { folder.into_owned() };
    Sha256::digest(folder.as_bytes()).iter().take(8).map(|b| format!("{b:02x}")).collect()
}

/// Both ends of a connection as lines: what comes in, and where to put what
/// goes out. Either end closing ends both.
pub fn lines<S: AsyncRead + AsyncWrite + Send + 'static>(stream: S) -> (mpsc::Receiver<String>, mpsc::Sender<String>) {
    let (read, mut write) = tokio::io::split(stream);
    let (in_tx, in_rx) = mpsc::channel(16);
    let (out_tx, mut out_rx) = mpsc::channel::<String>(16);
    tokio::spawn(async move {
        let reading = async {
            let mut read = BufReader::new(read);
            loop {
                let mut line = Vec::new();
                match (&mut read).take(LONGEST_LINE).read_until(b'\n', &mut line).await {
                    Ok(n) if n > 0 && line.ends_with(b"\n") => {}
                    _ => return,
                }
                let Ok(line) = String::from_utf8(line) else { return };
                if in_tx.send(line).await.is_err() {
                    return;
                }
            }
        };
        let writing = async {
            while let Some(mut line) = out_rx.recv().await {
                line.push('\n');
                if write.write_all(line.as_bytes()).await.is_err() || write.flush().await.is_err() {
                    return;
                }
            }
        };
        tokio::select! {
            () = reading => {}
            () = writing => {}
        }
    });
    (in_rx, out_tx)
}

#[cfg(windows)]
mod os {
    use super::*;
    use std::os::windows::io::AsRawHandle;
    use tokio::net::windows::named_pipe::{ClientOptions, NamedPipeClient, NamedPipeServer, ServerOptions};
    use windows_sys::Win32::Foundation::{CloseHandle, LocalFree, ERROR_PIPE_BUSY, HANDLE};
    use windows_sys::Win32::Security::Authorization::{ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, GetSecurityInfo, SDDL_REVISION_1, SE_KERNEL_OBJECT};
    use windows_sys::Win32::Security::{GetTokenInformation, TokenUser, OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID, SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER};
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    fn name() -> String {
        format!(r"\\.\pipe\rustcord-mcp-{}", tag())
    }

    /// A SID as text ("S-1-5-21-…").
    ///
    /// # Safety
    ///
    /// `sid` is a valid one.
    unsafe fn sid_text(sid: PSID) -> Option<String> {
        let mut text = std::ptr::null_mut();
        if ConvertSidToStringSidW(sid, &mut text) == 0 {
            return None;
        }
        let len = (0..).take_while(|&i| *text.add(i) != 0).count();
        let out = String::from_utf16_lossy(std::slice::from_raw_parts(text, len));
        LocalFree(text.cast());
        Some(out)
    }

    /// The Windows user this program runs as.
    fn me() -> Option<String> {
        // (TOKEN_USER and the SID behind it: 68 bytes at most. Words, for
        // the pointer in it.)
        let mut buf = [0u64; 32];
        // SAFETY: the token is this process's own and closed again; Windows
        // is told how big the buffer is.
        unsafe {
            let mut token: HANDLE = std::ptr::null_mut();
            if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
                return None;
            }
            let mut used = 0;
            let got = GetTokenInformation(token, TokenUser, buf.as_mut_ptr().cast(), std::mem::size_of_val(&buf) as u32, &mut used);
            CloseHandle(token);
            if got == 0 {
                return None;
            }
            sid_text((*buf.as_ptr().cast::<TOKEN_USER>()).User.Sid)
        }
    }

    /// Whose the pipe at the other end is.
    fn owner(pipe: &NamedPipeClient) -> Option<String> {
        let (mut sid, mut all): (PSID, PSECURITY_DESCRIPTOR) = (std::ptr::null_mut(), std::ptr::null_mut());
        // SAFETY: an open handle, and a descriptor Windows allocates that is
        // freed once the SID in it was read.
        unsafe {
            let none = std::ptr::null_mut();
            if GetSecurityInfo(pipe.as_raw_handle(), SE_KERNEL_OBJECT, OWNER_SECURITY_INFORMATION, &mut sid, none, none.cast(), none.cast(), &mut all) != 0 {
                return None;
            }
            let owner = sid_text(sid);
            LocalFree(all);
            owner
        }
    }

    /// Another instance of the pipe for the next to come. Only this user can
    /// open it (Windows would let everyone read it). `first`: and nobody else
    /// has one of that name.
    fn instance(first: bool) -> io::Result<NamedPipeServer> {
        let me = me().ok_or_else(|| io::Error::other("Windows didn't say which user this is"))?;
        let rules: Vec<u16> = format!("O:{me}D:P(A;;GA;;;{me})").encode_utf16().chain([0]).collect();
        let mut descriptor: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
        // SAFETY: NUL-terminated text, and a descriptor that lives until the
        // pipe is made.
        unsafe {
            if ConvertStringSecurityDescriptorToSecurityDescriptorW(rules.as_ptr(), SDDL_REVISION_1, &mut descriptor, std::ptr::null_mut()) == 0 {
                return Err(io::Error::last_os_error());
            }
            let mut attributes = SECURITY_ATTRIBUTES { nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32, lpSecurityDescriptor: descriptor, bInheritHandle: 0 };
            let made = ServerOptions::new().first_pipe_instance(first).create_with_security_attributes_raw(name(), std::ptr::addr_of_mut!(attributes).cast());
            LocalFree(descriptor);
            made
        }
    }

    pub struct Listener(NamedPipeServer);

    impl Listener {
        pub fn bind() -> io::Result<Self> {
            instance(true).map(Self)
        }

        pub async fn accept(&mut self) -> io::Result<NamedPipeServer> {
            self.0.connect().await?;
            let next = instance(false)?;
            Ok(std::mem::replace(&mut self.0, next))
        }
    }

    pub async fn connect() -> io::Result<NamedPipeClient> {
        let busy_until = std::time::Instant::now() + std::time::Duration::from_secs(2);
        let pipe = loop {
            match ClientOptions::new().open(name()) {
                Err(e) if e.raw_os_error() == Some(ERROR_PIPE_BUSY as i32) && std::time::Instant::now() < busy_until => {
                    tokio::time::sleep(std::time::Duration::from_millis(30)).await;
                }
                opened => break opened?,
            }
        };
        // (Every user on the PC can make a pipe of that name while RustCord
        // has none, and tell an AI app whatever they like through it.)
        if owner(&pipe).is_none_or(|owner| me() != Some(owner)) {
            return Err(io::Error::new(io::ErrorKind::PermissionDenied, "another Windows user has RustCord's pipe"));
        }
        Ok(pipe)
    }
}

#[cfg(unix)]
mod os {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use std::path::PathBuf;
    use tokio::net::{UnixListener, UnixStream};

    /// In the cache folder, which is this user's alone: found without any
    /// variable of the desktop's, which AI apps don't always hand on, and
    /// the same from inside a Flatpak. (A socket's path has to stay short.)
    fn path() -> io::Result<PathBuf> {
        let folder = crate::paths::cache_dir().ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no cache folder"))?;
        Ok(folder.join(format!("mcp-{}.sock", tag())))
    }

    pub struct Listener(UnixListener);

    impl Listener {
        pub fn bind() -> io::Result<Self> {
            let path = path()?;
            if let Some(folder) = path.parent() {
                std::fs::create_dir_all(folder)?;
            }
            // (One a RustCord that is gone left behind: nobody answers on it.)
            if path.exists() && std::os::unix::net::UnixStream::connect(&path).is_err() {
                std::fs::remove_file(&path)?;
            }
            let listener = UnixListener::bind(&path)?;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
            Ok(Self(listener))
        }

        pub async fn accept(&mut self) -> io::Result<UnixStream> {
            self.0.accept().await.map(|(stream, _)| stream)
        }
    }

    impl Drop for Listener {
        fn drop(&mut self) {
            if let Ok(path) = path() {
                let _ = std::fs::remove_file(path);
            }
        }
    }

    pub async fn connect() -> io::Result<UnixStream> {
        UnixStream::connect(path()?).await
    }
}

pub use os::{connect, Listener};

/// Only on Windows: a test has no folder for a socket (see `paths`).
#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn both_ends_talk_in_lines_and_only_one_can_listen() {
        let _one = super::super::one_at_a_time();
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async {
            assert_eq!(connect().await.map(|_| ()).unwrap_err().kind(), io::ErrorKind::NotFound, "nobody listens yet");
            let mut listener = Listener::bind().unwrap();
            assert!(Listener::bind().is_err(), "a second one would take half the callers");
            let (theirs, ours) = tokio::join!(connect(), listener.accept());
            let (mut theirs_in, theirs_out) = lines(theirs.unwrap());
            let (mut ours_in, ours_out) = lines(ours.unwrap());
            theirs_out.send("{\"a\":1}".into()).await.unwrap();
            theirs_out.send("ü".repeat(50_000)).await.unwrap();
            assert_eq!(ours_in.recv().await.unwrap().trim_end(), "{\"a\":1}");
            assert_eq!(ours_in.recv().await.unwrap().trim_end().len(), 100_000);
            ours_out.send("hello".into()).await.unwrap();
            assert_eq!(theirs_in.recv().await.as_deref(), Some("hello\n"));
            // Another can come while the first is still there.
            let (second, _) = tokio::join!(connect(), listener.accept());
            drop(second.unwrap());
            // One end going closes the other.
            drop((theirs_in, theirs_out));
            assert_eq!(ours_in.recv().await, None);
        });
    }
}
