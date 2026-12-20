//! Keep the service manager's notification address private to bcon.
use std::ffi::OsStr;
use std::os::linux::net::SocketAddrExt;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::net::{SocketAddr, UnixDatagram};
use std::path::Path;

pub(crate) struct Service {
    address: Option<SocketAddr>,
    ready: bool,
}

impl Service {
    /// Called at startup, before creating threads or launching children.
    pub(crate) fn from_env() -> Self {
        let value = std::env::var_os("NOTIFY_SOCKET");
        std::env::remove_var("NOTIFY_SOCKET");
        Self::new(value.as_deref())
    }

    fn new(value: Option<&OsStr>) -> Self {
        let address = value.and_then(|path| {
            if let Some(name) = path.as_bytes().strip_prefix(b"@") {
                SocketAddr::from_abstract_name(name).ok()
            } else if Path::new(path).is_absolute() {
                SocketAddr::from_pathname(path).ok()
            } else {
                None
            }
        });
        Self { address, ready: false }
    }

    fn send(&self, message: &[u8]) -> std::io::Result<()> {
        if let Some(address) = &self.address {
            let socket = UnixDatagram::unbound()?;
            socket.set_nonblocking(true)?;
            socket.send_to_addr(message, address)?;
        }
        Ok(())
    }

    pub(crate) fn ready(&mut self) {
        if !self.ready {
            self.ready = self.send(b"READY=1").is_ok();
        }
    }
}

impl Drop for Service {
    fn drop(&mut self) {
        if self.ready {
            let _ = self.send(b"STOPPING=1");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check_notifications(path: &OsStr) {
        let mut service = Service::new(Some(path));
        let receiver = UnixDatagram::bind_addr(service.address.as_ref().unwrap()).unwrap();
        receiver.set_nonblocking(true).unwrap();
        drop(Service::new(Some(path))); // Failed startup.
        service.ready();
        service.ready();
        drop(service);

        let mut buf = [0; 32];
        for expected in [b"READY=1".as_slice(), b"STOPPING=1"] {
            let n = receiver.recv(&mut buf).unwrap();
            assert_eq!(&buf[..n], expected);
        }
        assert_eq!(receiver.recv(&mut buf).unwrap_err().kind(), std::io::ErrorKind::WouldBlock);
    }

    #[test]
    fn notify_service_lifecycle() {
        let name = format!("@bcon-test-{}", std::process::id());
        check_notifications(OsStr::new(&name));
        let dir = tempfile::tempdir().unwrap();
        check_notifications(dir.path().join("notify").as_os_str());
        assert!(Service::new(Some(OsStr::new("relative"))).address.is_none());
    }
}
