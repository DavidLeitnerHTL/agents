use serde_json::Value;
use std::fs::File;
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::Path;
use std::time::SystemTime;

#[derive(Default)]
pub(crate) struct LogCursor {
    offset: u64,
    anchor: Vec<u8>,
    stamp: Option<(u64, Option<SystemTime>, Option<SystemTime>)>,
}

pub(crate) struct LogUpdate {
    pub reset: bool,
    pub rows: Vec<(u64, Value)>,
}

impl LogCursor {
    pub fn read(&mut self, path: &Path) -> io::Result<Option<LogUpdate>> {
        let mut file = match File::open(path) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                let reset = self.stamp.is_some();
                *self = Self::default();
                return Ok(reset.then(|| LogUpdate {
                    reset,
                    rows: Vec::new(),
                }));
            }
            Err(error) => return Err(error),
        };
        let meta = file.metadata()?;
        let stamp = (meta.len(), meta.modified().ok(), meta.created().ok());
        if self.stamp == Some(stamp) {
            return Ok(None);
        }
        let reset = meta.len() < self.offset
            || self
                .stamp
                .is_some_and(|old| old.2 != stamp.2 || old.0 == stamp.0)
            || anchor(&mut file, self.offset)? != self.anchor;
        let mut offset = if reset { 0 } else { self.offset };
        file.seek(SeekFrom::Start(offset))?;
        let mut reader = BufReader::new((&mut file).take(meta.len() - offset));
        let mut rows = Vec::new();
        let mut line = Vec::new();
        loop {
            line.clear();
            let count = reader.read_until(b'\n', &mut line)?;
            if line.last() != Some(&b'\n') {
                break;
            }
            let bytes = if offset == 0 {
                line.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&line)
            } else {
                &line
            };
            if let Ok(value) = serde_json::from_slice(bytes) {
                rows.push((offset, value));
            }
            offset += count as u64;
        }
        self.anchor = anchor(&mut file, offset)?;
        self.offset = offset;
        self.stamp = Some(stamp);
        Ok(Some(LogUpdate { reset, rows }))
    }
}

fn anchor(file: &mut File, offset: u64) -> io::Result<Vec<u8>> {
    let length = offset.min(256);
    file.seek(SeekFrom::Start(offset - length))?;
    let mut bytes = vec![0; length as usize];
    file.read_exact(&mut bytes)?;
    Ok(bytes)
}
