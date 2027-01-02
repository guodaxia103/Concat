// SPDX-License-Identifier: AGPL-3.0-or-later
//! File revisions for the editor, content identities for background workers.
use concat_core::Halt;
use sha2::{Digest, Sha256};
use std::{
    collections::VecDeque,
    fs::{File, Metadata},
    io::{self, Read},
    path::Path,
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::SystemTime,
};

/// A cheap snapshot for invalidating live data. Never use as a persistent key:
/// even renaming an unchanged file can advance its change stamp.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Revision {
    length: u64,
    modified: Option<SystemTime>,
    created: Option<SystemTime>,
    #[cfg(unix)]
    change: (u64, u64, i64, i64),
    #[cfg(windows)]
    change: Option<Change>,
}

#[cfg(windows)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Change {
    volume: u64,
    file: [u8; 16],
    time: i64,
    usn: Option<i64>,
}

impl From<Metadata> for Revision {
    fn from(meta: Metadata) -> Self {
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt;
        Self {
            length: meta.len(),
            modified: meta.modified().ok(),
            created: meta.created().ok(),
            #[cfg(unix)]
            change: (meta.dev(), meta.ino(), meta.ctime(), meta.ctime_nsec()),
            #[cfg(windows)]
            change: None,
        }
    }
}

impl Revision {
    /// Metadata only, including where no change journal is available.
    pub fn of(path: &Path) -> Option<Self> {
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            use windows_sys::Win32::Storage::FileSystem::FILE_READ_ATTRIBUTES;
            let file = File::options()
                .access_mode(FILE_READ_ATTRIBUTES)
                .open(path)
                .ok()?;
            Self::of_file(&file).ok()
        }
        #[cfg(not(windows))]
        std::fs::metadata(path).ok().map(Self::from)
    }

    fn of_file(file: &File) -> io::Result<Self> {
        let revision = Self::from(file.metadata()?);
        #[cfg(windows)]
        let revision = Self {
            change: change_stamp(file),
            ..revision
        };
        Ok(revision)
    }

    fn reusable(self) -> bool {
        #[cfg(windows)]
        {
            self.change.is_some_and(|stamp| stamp.usn.is_some())
        }
        #[cfg(unix)]
        {
            // Do not memoize within the filesystem clock tick of a write,
            // or when only whole seconds are available.
            let (_, inode, sec, nanos) = self.change;
            inode != 0
                && nanos != 0
                && SystemTime::now()
                    .duration_since(SystemTime::UNIX_EPOCH)
                    .is_ok_and(|now| now.as_secs() as i64 > sec)
        }
        #[cfg(not(any(unix, windows)))]
        false
    }
}

// Two writes can share a Windows clock tick even after restoring LastWriteTime.
// Consult the per-file journal, without opening a volume or requiring admin.
#[cfg(windows)]
fn change_stamp(file: &File) -> Option<Change> {
    use std::{os::windows::io::AsRawHandle, ptr};
    use windows_sys::Win32::{
        Storage::FileSystem::{
            FILE_BASIC_INFO, FILE_ID_INFO, FileBasicInfo, FileIdInfo, GetFileInformationByHandleEx,
        },
        System::{
            IO::DeviceIoControl,
            Ioctl::{FSCTL_READ_FILE_USN_DATA, USN_RECORD_V2, USN_RECORD_V3},
        },
    };
    let handle = file.as_raw_handle();
    let mut basic = FILE_BASIC_INFO::default();
    let mut id = FILE_ID_INFO::default();
    let mut record = [0u8; 1024];
    let mut size = 0;
    // SAFETY: file outlives the synchronous calls. Each buffer has the indicated
    // size and type. The variable-size record below is decoded as bytes.
    let journal = unsafe {
        if GetFileInformationByHandleEx(
            handle,
            FileBasicInfo,
            ptr::from_mut(&mut basic).cast(),
            size_of::<FILE_BASIC_INFO>() as u32,
        ) == 0
        {
            return None;
        }
        if GetFileInformationByHandleEx(
            handle,
            FileIdInfo,
            ptr::from_mut(&mut id).cast(),
            size_of::<FILE_ID_INFO>() as u32,
        ) == 0
        {
            return Some(Change {
                time: basic.ChangeTime,
                ..Default::default()
            });
        }
        DeviceIoControl(
            handle,
            FSCTL_READ_FILE_USN_DATA,
            ptr::null(),
            0,
            record.as_mut_ptr().cast(),
            record.len() as u32,
            &mut size,
            ptr::null_mut(),
        )
    };
    let usn = (journal != 0 && size >= 8)
        .then(|| {
            let offset = match u16::from_le_bytes([record[4], record[5]]) {
                2 => std::mem::offset_of!(USN_RECORD_V2, Usn),
                3 => std::mem::offset_of!(USN_RECORD_V3, Usn),
                _ => return None,
            };
            let bytes = record.get(..size as usize)?.get(offset..offset + 8)?;
            Some(i64::from_le_bytes(bytes.try_into().ok()?))
        })
        .flatten()
        .filter(|&n| n > 0);
    Some(Change {
        volume: id.VolumeSerialNumber,
        file: id.FileId.Identifier,
        time: basic.ChangeTime,
        usn,
    })
}

/// SHA-256 of a freshly opened file. Call on a worker: the first lookup
/// streams the whole file. Never hold the memo lock over I/O or hashing.
pub fn digest(path: &Path, mut file: File, cancel: &AtomicBool) -> Result<String, Halt> {
    static RECENT: Mutex<VecDeque<(Revision, String)>> = Mutex::new(VecDeque::new());
    let recent = || RECENT.lock().unwrap_or_else(|e| e.into_inner());
    let told = |e: io::Error| format!("{}: {e}", path.display());
    let before = Revision::of_file(&file).map_err(told)?;
    let reusable = before.reusable();
    if reusable && let Some((_, key)) = recent().iter().find(|(rev, _)| *rev == before) {
        return Ok(key.clone());
    }
    let mut hash = Sha256::new();
    let mut buffer = vec![0; before.length.clamp(1, 256 * 1024) as usize];
    let mut remaining = before.length;
    // A stopped analysis may still return a cached result. Allow a memo
    // hit or a single bounded lookup, but never start or continue a long read.
    while remaining != 0 {
        if (remaining != before.length || remaining > buffer.len() as u64)
            && cancel.load(Ordering::Relaxed)
        {
            return Err(Halt::Cancelled);
        }
        let size = remaining.min(buffer.len() as u64) as usize;
        file.read_exact(&mut buffer[..size]).map_err(told)?;
        hash.update(&buffer[..size]);
        remaining -= size as u64;
    }
    if Revision::of(path) != Some(before) {
        return Err(format!("{} changed during reading", path.display()).into());
    }
    let key = format!("{:x}", hash.finalize());
    if reusable {
        let mut memo = recent();
        memo.push_front((before, key.clone()));
        memo.truncate(512);
    }
    Ok(key)
}
