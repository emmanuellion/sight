//! The server's shared files: on its disk while someone is in the call, sealed with a key only
//! the players have (see FILE_NEW). Each file is its chunks, each in a slot of the same size.

use crate::{CHUNK, FILE_FULL, FILE_MAX, FILE_OK, FILE_TOO_BIG, TAG};
use std::{
    collections::HashMap,
    fs::File,
    io,
    path::{Path, PathBuf},
};

/// A sealed chunk: CHUNK bytes (fewer for the last) and their tag.
const SLOT: u64 = (CHUNK + TAG) as u64;
/// Disk the shared files of a call may take, all together.
/// shortcut: a fixed 4 GB, not the disk's free space; read it (statvfs) if the server's disk is small.
const KEPT: u64 = 4 << 30;
/// Chunks a request may ask for at once: its answers stay a small burst.
pub const GET_MAX: u32 = 32;

/// How many chunks a file of `size` bytes has.
pub fn chunks(size: u64) -> u32 {
    size.div_ceil(CHUNK as u64) as u32
}

/// The sealed length of chunk `index` of a file of `size` bytes.
pub fn sealed_len(size: u64, index: u32) -> usize {
    let start = index as u64 * CHUNK as u64;
    (size - start).min(CHUNK as u64) as usize + TAG
}

struct Stored {
    file: File,
    size: u64,
    /// One bit per chunk received, and how many are still missing: served once complete.
    got: Vec<u64>,
    missing: u32,
}

pub struct Store {
    dir: PathBuf,
    files: HashMap<[u8; 8], Stored>,
    used: u64,
}

impl Store {
    /// Files go in `dir`; whatever an earlier run left there is deleted.
    pub fn new(dir: &Path) -> Store {
        let mut store = Store { dir: dir.to_path_buf(), files: HashMap::new(), used: 0 };
        store.clear();
        store
    }

    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    /// Deletes every file: the call emptied.
    pub fn clear(&mut self) {
        self.files.clear();
        self.used = 0;
        let _ = std::fs::remove_dir_all(&self.dir);
        if let Err(e) = std::fs::create_dir_all(&self.dir) {
            eprintln!("fichiers partagés : dossier {} impossible ({e})", self.dir.display());
        }
    }

    /// A new file of `size` bytes (before sealing). Asked again (our answer was lost): FILE_OK again.
    pub fn create(&mut self, id: [u8; 8], size: u64) -> u8 {
        if let Some(f) = self.files.get(&id) {
            return if f.size == size { FILE_OK } else { FILE_FULL };
        }
        if size > FILE_MAX {
            return FILE_TOO_BIG;
        }
        let disk = chunks(size) as u64 * SLOT;
        if self.used + disk > KEPT {
            return FILE_FULL;
        }
        let name: String = id.iter().map(|b| format!("{b:02x}")).collect();
        let file = match File::options().read(true).write(true).create_new(true).open(self.dir.join(name)) {
            Ok(f) => f,
            Err(e) => {
                eprintln!("fichier partagé non créé ({e})");
                return FILE_FULL;
            }
        };
        let n = chunks(size);
        let got = vec![0; (n as usize).div_ceil(64)];
        self.files.insert(id, Stored { file, size, got, missing: n });
        self.used += disk;
        FILE_OK
    }

    /// Chunk `index` of file `id`. True if it is kept (or was already): the sender is answered.
    pub fn put(&mut self, id: [u8; 8], index: u32, sealed: &[u8]) -> bool {
        let Some(f) = self.files.get_mut(&id) else { return false };
        if index >= chunks(f.size) || sealed.len() != sealed_len(f.size, index) {
            return false;
        }
        let (word, bit) = (index as usize / 64, 1u64 << (index % 64));
        if f.got[word] & bit != 0 {
            return true;
        }
        if let Err(e) = write_at(&f.file, sealed, index as u64 * SLOT) {
            eprintln!("fichier partagé : écriture impossible ({e})");
            return false;
        }
        f.got[word] |= bit;
        f.missing -= 1;
        true
    }

    /// Chunks `index..index + count` of a complete file, each to `send(index, sealed)`. False if
    /// there is no such file (any more); nothing is sent while it is still coming.
    pub fn get(&self, id: [u8; 8], index: u32, count: u32, mut send: impl FnMut(u32, &[u8])) -> bool {
        let Some(f) = self.files.get(&id) else { return false };
        if f.missing > 0 {
            return true;
        }
        let mut buf = [0; SLOT as usize];
        let end = chunks(f.size).min(index.saturating_add(count.min(GET_MAX)));
        for i in index..end {
            let sealed = &mut buf[..sealed_len(f.size, i)];
            if read_at(&f.file, sealed, i as u64 * SLOT).is_ok() {
                send(i, sealed);
            }
        }
        true
    }
}

/// Writes all of `buf` at `offset`, without moving a shared cursor.
pub fn write_at(f: &File, buf: &[u8], offset: u64) -> io::Result<()> {
    #[cfg(unix)]
    return std::os::unix::fs::FileExt::write_all_at(f, buf, offset);
    #[cfg(windows)]
    {
        let mut done = 0;
        while done < buf.len() {
            match std::os::windows::fs::FileExt::seek_write(f, &buf[done..], offset + done as u64)? {
                0 => return Err(io::ErrorKind::WriteZero.into()),
                n => done += n,
            }
        }
        Ok(())
    }
}

/// Fills `buf` from `offset`.
pub fn read_at(f: &File, buf: &mut [u8], offset: u64) -> io::Result<()> {
    #[cfg(unix)]
    return std::os::unix::fs::FileExt::read_exact_at(f, buf, offset);
    #[cfg(windows)]
    {
        let mut done = 0;
        while done < buf.len() {
            match std::os::windows::fs::FileExt::seek_read(f, &mut buf[done..], offset + done as u64)? {
                0 => return Err(io::ErrorKind::UnexpectedEof.into()),
                n => done += n,
            }
        }
        Ok(())
    }
}

#[test]
fn files_are_kept_until_cleared() {
    let dir = std::env::temp_dir().join(format!("sight-store-{}", std::process::id()));
    let mut s = Store::new(&dir);
    let size = CHUNK as u64 + 5; // two chunks, the second of 5 bytes
    assert_eq!(s.create([1; 8], FILE_MAX + 1), FILE_TOO_BIG);
    assert_eq!(s.create([1; 8], size), FILE_OK);
    assert_eq!(s.create([1; 8], size), FILE_OK); // asked again
    let (a, b) = (vec![7; CHUNK + TAG], vec![9; 5 + TAG]);
    assert!(!s.put([1; 8], 1, &a)); // wrong length for the last chunk
    assert!(!s.put([1; 8], 2, &b)); // past the end
    assert!(s.put([1; 8], 1, &b));
    let mut got = vec![];
    assert!(s.get([1; 8], 0, 10, |i, c| got.push((i, c.to_vec()))));
    assert!(got.is_empty()); // not complete yet
    assert!(s.put([1; 8], 0, &a));
    assert!(s.put([1; 8], 0, &a)); // sent again: answered again
    assert!(s.get([1; 8], 0, 10, |i, c| got.push((i, c.to_vec()))));
    assert_eq!(got, [(0, a), (1, b)]);
    assert!(!s.get([2; 8], 0, 1, |_, _| ()));
    s.clear();
    assert!(!s.get([1; 8], 0, 1, |_, _| ()));
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
    let _ = std::fs::remove_dir_all(dir);
}
