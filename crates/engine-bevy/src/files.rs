//! Access to the files that components and scripts name. The errors are written to follow a path.

use std::{
    fs::{self, File},
    io::{ErrorKind, Read},
    path::{Component, Path, Prefix},
};

/// Refuses other machines. Scripts may come from strangers, and have no other way to the network.
pub(crate) fn check_place(path: &Path) -> Result<(), String> {
    match path.components().next() {
        Some(Component::Prefix(prefix))
            if !matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)) =>
        {
            Err("must be on a disk of this machine".to_owned())
        }
        _ => Ok(()),
    }
}

pub(crate) fn read(path: &Path) -> Result<Vec<u8>, String> {
    read_start(path, u64::MAX)
}

/// Reads up to `size` bytes. Only of files, because reading a device such as `/dev/stdin` might never end.
pub(crate) fn read_start(path: &Path, size: u64) -> Result<Vec<u8>, String> {
    let content = fs::metadata(path).and_then(|it| {
        let mut content = Vec::new();
        if it.is_file() {
            File::open(path)?.take(size).read_to_end(&mut content)?;
        }
        Ok(it.is_file().then_some(content))
    });
    match content {
        Ok(content) => content.ok_or_else(|| "is not a file".to_owned()),
        Err(error) if error.kind() == ErrorKind::NotFound => Err("does not exist".to_owned()),
        Err(error) => Err(error.to_string()),
    }
}
