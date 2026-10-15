//! Sincronización explícita de DMA-BUF con syncobj timeline de DRM.
//!
//! veadotube (libfunnel) entrega cada buffer con dos syncobj: el consumidor
//! espera el punto de adquisición antes de leer y señala el de liberación al
//! terminar. Sólo se usan ioctls del núcleo DRM, comunes a todos los drivers.

use nix::libc;
use std::{
    ffi::CString,
    fs, io,
    os::{
        fd::{AsRawFd, BorrowedFd, FromRawFd, OwnedFd},
        unix::ffi::OsStrExt,
    },
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

const DRM_CAP_SYNCOBJ_TIMELINE: u64 = 0x14;
const DRM_SYNCOBJ_WAIT_FLAGS_WAIT_FOR_SUBMIT: u32 = 1 << 1;

/// `DRM_IOWR(nr, tamaño)`: lectura y escritura con el tipo `'d'`.
const fn drm_iowr(nr: u32, size: usize) -> libc::c_ulong {
    ((3 << 30) | ((size as u32) << 16) | ((b'd' as u32) << 8) | nr) as libc::c_ulong
}

#[repr(C)]
struct GetCap {
    capability: u64,
    value: u64,
}

#[repr(C)]
struct SyncobjDestroy {
    handle: u32,
    pad: u32,
}

#[repr(C)]
struct SyncobjHandle {
    handle: u32,
    flags: u32,
    fd: i32,
    pad: u32,
}

#[repr(C)]
struct TimelineWait {
    handles: u64,
    points: u64,
    timeout_nsec: i64,
    count_handles: u32,
    flags: u32,
    first_signaled: u32,
    pad: u32,
}

#[repr(C)]
struct TimelineArray {
    handles: u64,
    points: u64,
    count_handles: u32,
    flags: u32,
}

const DRM_IOCTL_GET_CAP: libc::c_ulong = drm_iowr(0x0c, size_of::<GetCap>());
const DRM_IOCTL_SYNCOBJ_DESTROY: libc::c_ulong = drm_iowr(0xc0, size_of::<SyncobjDestroy>());
const DRM_IOCTL_SYNCOBJ_FD_TO_HANDLE: libc::c_ulong = drm_iowr(0xc2, size_of::<SyncobjHandle>());
const DRM_IOCTL_SYNCOBJ_TIMELINE_WAIT: libc::c_ulong = drm_iowr(0xca, size_of::<TimelineWait>());
const DRM_IOCTL_SYNCOBJ_TIMELINE_SIGNAL: libc::c_ulong = drm_iowr(0xcd, size_of::<TimelineArray>());

fn ioctl<T>(fd: &OwnedFd, request: libc::c_ulong, argument: &mut T) -> io::Result<()> {
    loop {
        // SAFETY: cada petición se usa con la estructura `repr(C)` que declara
        // su tamaño, y el descriptor sigue abierto mientras dura la llamada.
        let result = unsafe { libc::ioctl(fd.as_raw_fd(), request, argument as *mut T) };
        if result >= 0 {
            return Ok(());
        }
        let error = io::Error::last_os_error();
        if error.kind() != io::ErrorKind::Interrupted {
            return Err(error);
        }
    }
}

/// Nodo DRM abierto. Se clona barato: los syncobj importados lo comparten.
#[derive(Clone)]
pub struct DrmDevice {
    fd: Arc<OwnedFd>,
    path: PathBuf,
}

impl DrmDevice {
    pub fn open(path: &Path) -> io::Result<Self> {
        let raw_path = CString::new(path.as_os_str().as_bytes())
            .map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
        // SAFETY: ruta terminada en NUL; el descriptor devuelto pasa a OwnedFd.
        let fd = unsafe { libc::open(raw_path.as_ptr(), libc::O_RDWR | libc::O_CLOEXEC) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Self {
            // SAFETY: `open` acaba de devolver un descriptor propio y válido.
            fd: Arc::new(unsafe { OwnedFd::from_raw_fd(fd) }),
            path: path.to_path_buf(),
        })
    }

    /// Primer nodo `/dev/dri/renderD*` que admite syncobj timeline.
    pub fn first_render_node() -> Option<Self> {
        let mut nodes = fs::read_dir("/dev/dri")
            .ok()?
            .filter_map(|entry| entry.ok().map(|entry| entry.path()))
            .filter(|path| {
                path.file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.starts_with("renderD"))
            })
            .collect::<Vec<_>>();
        nodes.sort();
        nodes
            .iter()
            .filter_map(|path| Self::open(path).ok())
            .find(Self::supports_timeline)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn supports_timeline(&self) -> bool {
        let mut cap = GetCap {
            capability: DRM_CAP_SYNCOBJ_TIMELINE,
            value: 0,
        };
        ioctl(&self.fd, DRM_IOCTL_GET_CAP, &mut cap).is_ok() && cap.value != 0
    }

    /// Importa un syncobj recibido como descriptor (p. ej. desde PipeWire).
    /// El descriptor original sigue siendo de quien lo entregó.
    pub fn import_syncobj(&self, fd: BorrowedFd<'_>) -> io::Result<Syncobj> {
        let mut argument = SyncobjHandle {
            handle: 0,
            flags: 0,
            fd: fd.as_raw_fd(),
            pad: 0,
        };
        ioctl(&self.fd, DRM_IOCTL_SYNCOBJ_FD_TO_HANDLE, &mut argument)?;
        Ok(Syncobj {
            device: self.clone(),
            handle: argument.handle,
        })
    }
}

/// Syncobj importado en un `DrmDevice`; se destruye al soltarlo.
pub struct Syncobj {
    device: DrmDevice,
    handle: u32,
}

impl Syncobj {
    /// Espera a que el punto se envíe y se señale, como mucho `timeout`.
    /// Un plazo agotado devuelve `ETIME`.
    pub fn wait(&self, point: u64, timeout: Duration) -> io::Result<()> {
        let mut now = libc::timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        // SAFETY: `now` es una estructura válida para el reloj monotónico.
        unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut now) };
        let deadline = now
            .tv_sec
            .saturating_mul(1_000_000_000)
            .saturating_add(now.tv_nsec)
            .saturating_add(timeout.as_nanos().min(i64::MAX as u128) as i64);
        let handles = [self.handle];
        let points = [point];
        let mut argument = TimelineWait {
            handles: handles.as_ptr() as u64,
            points: points.as_ptr() as u64,
            timeout_nsec: deadline,
            count_handles: 1,
            flags: DRM_SYNCOBJ_WAIT_FLAGS_WAIT_FOR_SUBMIT,
            first_signaled: 0,
            pad: 0,
        };
        ioctl(
            &self.device.fd,
            DRM_IOCTL_SYNCOBJ_TIMELINE_WAIT,
            &mut argument,
        )
    }

    /// Señala el punto desde la CPU: el emisor puede reutilizar el buffer.
    pub fn signal(&self, point: u64) -> io::Result<()> {
        let handles = [self.handle];
        let points = [point];
        let mut argument = TimelineArray {
            handles: handles.as_ptr() as u64,
            points: points.as_ptr() as u64,
            count_handles: 1,
            flags: 0,
        };
        ioctl(
            &self.device.fd,
            DRM_IOCTL_SYNCOBJ_TIMELINE_SIGNAL,
            &mut argument,
        )
    }
}

impl Drop for Syncobj {
    fn drop(&mut self) {
        let mut argument = SyncobjDestroy {
            handle: self.handle,
            pad: 0,
        };
        let _ = ioctl(&self.device.fd, DRM_IOCTL_SYNCOBJ_DESTROY, &mut argument);
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::os::fd::AsFd;

    #[repr(C)]
    struct SyncobjCreate {
        handle: u32,
        flags: u32,
    }

    const DRM_IOCTL_SYNCOBJ_CREATE: libc::c_ulong = drm_iowr(0xbf, size_of::<SyncobjCreate>());
    const DRM_IOCTL_SYNCOBJ_HANDLE_TO_FD: libc::c_ulong =
        drm_iowr(0xc1, size_of::<SyncobjHandle>());

    /// Crea un syncobj y lo exporta como descriptor, como hace el emisor.
    pub(crate) fn exported_syncobj(device: &DrmDevice) -> OwnedFd {
        let mut create = SyncobjCreate {
            handle: 0,
            flags: 0,
        };
        ioctl(&device.fd, DRM_IOCTL_SYNCOBJ_CREATE, &mut create).unwrap();
        let mut export = SyncobjHandle {
            handle: create.handle,
            flags: 0,
            fd: -1,
            pad: 0,
        };
        ioctl(&device.fd, DRM_IOCTL_SYNCOBJ_HANDLE_TO_FD, &mut export).unwrap();
        let mut destroy = SyncobjDestroy {
            handle: create.handle,
            pad: 0,
        };
        ioctl(&device.fd, DRM_IOCTL_SYNCOBJ_DESTROY, &mut destroy).unwrap();
        // SAFETY: HANDLE_TO_FD devuelve un descriptor nuevo y propio.
        unsafe { OwnedFd::from_raw_fd(export.fd) }
    }

    #[test]
    fn ioctl_numbers_match_the_kernel_headers() {
        assert_eq!(DRM_IOCTL_GET_CAP, 0xc010_640c);
        assert_eq!(DRM_IOCTL_SYNCOBJ_CREATE, 0xc008_64bf);
        assert_eq!(DRM_IOCTL_SYNCOBJ_DESTROY, 0xc008_64c0);
        assert_eq!(DRM_IOCTL_SYNCOBJ_HANDLE_TO_FD, 0xc010_64c1);
        assert_eq!(DRM_IOCTL_SYNCOBJ_FD_TO_HANDLE, 0xc010_64c2);
        assert_eq!(DRM_IOCTL_SYNCOBJ_TIMELINE_WAIT, 0xc028_64ca);
        assert_eq!(DRM_IOCTL_SYNCOBJ_TIMELINE_SIGNAL, 0xc018_64cd);
    }

    #[test]
    fn imported_timeline_waits_for_the_signaled_point() {
        // Sin GPU con syncobj timeline (p. ej. en CI) no hay nada que probar.
        let Some(device) = DrmDevice::first_render_node() else {
            return;
        };
        let exported = exported_syncobj(&device);
        let syncobj = device.import_syncobj(exported.as_fd()).unwrap();
        let error = syncobj.wait(1, Duration::from_millis(5)).unwrap_err();
        assert_eq!(error.raw_os_error(), Some(libc::ETIME));
        syncobj.signal(1).unwrap();
        syncobj.wait(1, Duration::from_millis(5)).unwrap();
        // Un punto posterior aún no se ha señalado.
        assert!(syncobj.wait(2, Duration::from_millis(5)).is_err());
    }
}
