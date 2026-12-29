//! Reading and writing files without surprising the user: line endings and
//! byte-order marks round-trip, saves are atomic where that is safe, and
//! symlinks, hard links, permissions and ownership survive a save.

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use ropey::Rope;

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum LineEnding {
    Lf,
    CrLf,
}

impl LineEnding {
    pub fn name(self) -> &'static str {
        match self {
            Self::Lf => "LF",
            Self::CrLf => "CRLF",
        }
    }
}

/// How the bytes on disk relate to the editable text.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Format {
    pub line_ending: LineEnding,
    pub bom: bool,
}

impl Default for Format {
    fn default() -> Self {
        Self { line_ending: LineEnding::Lf, bom: false }
    }
}

/// Identifies a version of a file on disk, to notice changes made by others.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiskStamp {
    modified: Option<SystemTime>,
    len: u64,
}

impl DiskStamp {
    fn of(meta: &fs::Metadata) -> Self {
        Self { modified: meta.modified().ok(), len: meta.len() }
    }
}

/// Something about a loaded file the user should know.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum LoadIssue {
    /// Not valid UTF-8; invalid bytes were replaced, so saving would corrupt it.
    InvalidUtf8,
    /// Both CRLF and bare LF line breaks; saving will use the majority.
    MixedLineEndings,
}

#[derive(Debug)]
pub struct Decoded {
    pub text: String,
    pub format: Format,
    pub issue: Option<LoadIssue>,
}

/// Turns file bytes into editable text (line breaks as `\n`).
pub fn decode(bytes: Vec<u8>) -> Decoded {
    const BOM: &[u8] = b"\xEF\xBB\xBF";
    let bom = bytes.starts_with(BOM);
    let bytes = if bom { bytes[BOM.len()..].to_vec() } else { bytes };
    let (text, invalid) = match String::from_utf8(bytes) {
        Ok(s) => (s, false),
        Err(e) => (String::from_utf8_lossy(e.as_bytes()).into_owned(), true),
    };
    let crlf = text.matches("\r\n").count();
    let lf_only = text.matches('\n').count() - crlf;
    let line_ending = if crlf > lf_only { LineEnding::CrLf } else { LineEnding::Lf };
    let text = match line_ending {
        LineEnding::CrLf => text.replace("\r\n", "\n"),
        // Stray CRs in an LF file stay visible (as ^M) rather than vanish.
        LineEnding::Lf => text,
    };
    let issue = if invalid {
        Some(LoadIssue::InvalidUtf8)
    } else if crlf > 0 && lf_only > 0 && line_ending == LineEnding::CrLf {
        Some(LoadIssue::MixedLineEndings)
    } else {
        None
    };
    Decoded { text, format: Format { line_ending, bom }, issue }
}

pub fn encode(text: &Rope, format: Format, out: &mut impl Write) -> io::Result<()> {
    if format.bom {
        out.write_all(b"\xEF\xBB\xBF")?;
    }
    for chunk in text.chunks() {
        match format.line_ending {
            LineEnding::Lf => out.write_all(chunk.as_bytes())?,
            LineEnding::CrLf => {
                for (i, part) in chunk.split('\n').enumerate() {
                    if i > 0 {
                        out.write_all(b"\r\n")?;
                    }
                    out.write_all(part.as_bytes())?;
                }
            }
        }
    }
    Ok(())
}

pub struct Loaded {
    pub decoded: Decoded,
    pub stamp: DiskStamp,
}

/// Reads a file; `Ok(None)` if it does not exist yet (a new file).
pub fn load(path: &Path) -> io::Result<Option<Loaded>> {
    let meta = match fs::metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    if meta.is_dir() {
        return Err(io::Error::new(io::ErrorKind::IsADirectory, "is a directory"));
    }
    let bytes = fs::read(path)?;
    Ok(Some(Loaded { decoded: decode(bytes), stamp: DiskStamp::of(&meta) }))
}

pub fn stamp(path: &Path) -> io::Result<Option<DiskStamp>> {
    match fs::metadata(path) {
        Ok(m) => Ok(Some(DiskStamp::of(&m))),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// Follows a chain of symlinks (even dangling ones) to the file that a write
/// through `path` should replace, so the links themselves survive.
fn resolve_symlinks(path: &Path) -> io::Result<PathBuf> {
    let mut current = path.to_path_buf();
    for _ in 0..40 {
        match fs::symlink_metadata(&current) {
            Ok(m) if m.file_type().is_symlink() => {
                let target = fs::read_link(&current)?;
                current = match current.parent() {
                    Some(dir) if target.is_relative() => dir.join(target),
                    _ => target,
                };
            }
            Ok(_) => return Ok(current),
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(current),
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::other("too many levels of symbolic links"))
}

#[cfg(unix)]
fn shares_inode(meta: &fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    meta.nlink() > 1
}

#[cfg(not(unix))]
fn shares_inode(_: &fs::Metadata) -> bool {
    false
}

#[cfg(unix)]
fn copy_ownership(file: &fs::File, meta: &fs::Metadata) {
    use std::os::unix::fs::MetadataExt;
    if let Ok(now) = file.metadata()
        && (now.uid(), now.gid()) != (meta.uid(), meta.gid())
    {
        // Only root can give a file away; for everyone else the replacement
        // is theirs anyway, which is what any editor's save produces.
        let _ = std::os::unix::fs::fchown(file, Some(meta.uid()), Some(meta.gid()));
    }
}

#[cfg(not(unix))]
fn copy_ownership(_: &fs::File, _: &fs::Metadata) {}

/// Writes `text` to `path` and returns the new on-disk stamp.
///
/// Existing files are replaced atomically (temp file + rename) so a crash or
/// full disk never leaves a half-written file, except when the file has
/// other hard links or its directory is not writable: then it is rewritten in
/// place, as the alternative would detach or fail.
pub fn save(path: &Path, text: &Rope, format: Format) -> io::Result<DiskStamp> {
    let target = resolve_symlinks(path)?;
    let existing = match fs::metadata(&target) {
        Ok(m) => Some(m),
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => return Err(e),
    };
    if let Some(meta) = &existing {
        // Renaming over a read-only file would succeed; refuse like a direct
        // write would.
        OpenOptions::new().write(true).open(&target)?;
        if !shares_inode(meta)
            && let Some(stamp) = save_atomically(&target, text, format, meta)?
        {
            return Ok(stamp);
        }
    }
    let mut file = OpenOptions::new().write(true).create(true).truncate(true).open(&target)?;
    let mut out = io::BufWriter::new(&mut file);
    encode(text, format, &mut out)?;
    out.flush()?;
    drop(out);
    file.sync_all()?;
    Ok(DiskStamp::of(&file.metadata()?))
}

/// `Ok(None)` when the directory does not allow creating the temp file.
fn save_atomically(target: &Path, text: &Rope, format: Format, meta: &fs::Metadata) -> io::Result<Option<DiskStamp>> {
    let dir = match target.parent() {
        Some(d) if !d.as_os_str().is_empty() => d,
        _ => Path::new("."),
    };
    let tmp = match tempfile::Builder::new().prefix(".nib-").suffix(".tmp").tempfile_in(dir) {
        Ok(t) => t,
        Err(e) if e.kind() == io::ErrorKind::PermissionDenied => return Ok(None),
        Err(e) => return Err(e),
    };
    {
        let mut out = io::BufWriter::new(tmp.as_file());
        encode(text, format, &mut out)?;
        out.flush()?;
    }
    tmp.as_file().set_permissions(meta.permissions())?;
    copy_ownership(tmp.as_file(), meta);
    tmp.as_file().sync_all()?;
    let file = tmp.persist(target).map_err(|e| e.error)?;
    // Make the rename itself durable; not all platforms can sync directories.
    if let Ok(d) = fs::File::open(dir) {
        let _ = d.sync_all();
    }
    Ok(Some(DiskStamp::of(&file.metadata()?)))
}

/// Last-resort copy of unsaved work (crash, hangup), next to the original
/// like nano's `.save` files. Never overwrites an existing file.
pub fn emergency_save(path: Option<&Path>, text: &Rope, format: Format) -> io::Result<PathBuf> {
    let base = match path {
        Some(p) => p.as_os_str().to_owned(),
        None => format!("nib.{}", std::process::id()).into(),
    };
    for n in 0..100 {
        let mut candidate = base.clone();
        candidate.push(if n == 0 { ".save".to_owned() } else { format!(".save.{n}") });
        let candidate = PathBuf::from(candidate);
        match OpenOptions::new().write(true).create_new(true).open(&candidate) {
            Ok(mut f) => {
                encode(text, format, &mut f)?;
                f.sync_all()?;
                return Ok(candidate);
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::other("no free .save file name"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn roundtrip(bytes: &[u8]) -> Vec<u8> {
        let d = decode(bytes.to_vec());
        let mut out = Vec::new();
        encode(&Rope::from_str(&d.text), d.format, &mut out).unwrap();
        out
    }

    #[test]
    fn files_round_trip_byte_for_byte() {
        for bytes in [
            &b"unix\nlines\n"[..],
            b"dos\r\nlines\r\n",
            b"\xEF\xBB\xBFbom\r\n",
            b"no trailing newline",
            b"",
            b"lf file with a stray \r\n in it\nand more\n",
        ] {
            assert_eq!(roundtrip(bytes), bytes, "{:?}", String::from_utf8_lossy(bytes));
        }
    }

    #[test]
    fn crlf_files_edit_as_plain_newlines() {
        let d = decode(b"a\r\nb\r\n".to_vec());
        assert_eq!(d.text, "a\nb\n");
        assert_eq!(d.format.line_ending, LineEnding::CrLf);
    }

    #[test]
    fn problems_are_reported() {
        assert_eq!(decode(b"ok\xFF\n".to_vec()).issue, Some(LoadIssue::InvalidUtf8));
        assert_eq!(decode(b"a\r\nb\r\nc\n".to_vec()).issue, Some(LoadIssue::MixedLineEndings));
        assert_eq!(decode(b"a\nb\n".to_vec()).issue, None);
    }

    fn rope(s: &str) -> Rope {
        Rope::from_str(s)
    }

    #[test]
    fn saving_creates_and_replaces_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("new.txt");
        save(&path, &rope("one\n"), Format::default()).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "one\n");
        save(&path, &rope("two\n"), Format { line_ending: LineEnding::CrLf, bom: false }).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "two\r\n");
        let leftovers: Vec<_> = fs::read_dir(dir.path()).unwrap().collect();
        assert_eq!(leftovers.len(), 1, "no temp files left behind");
    }

    #[cfg(unix)]
    #[test]
    fn saving_keeps_permissions_symlinks_and_hard_links() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("real.sh");
        fs::write(&real, "old").unwrap();
        fs::set_permissions(&real, fs::Permissions::from_mode(0o751)).unwrap();

        let link = dir.path().join("link.sh");
        std::os::unix::fs::symlink("real.sh", &link).unwrap();
        save(&link, &rope("via link"), Format::default()).unwrap();
        assert!(fs::symlink_metadata(&link).unwrap().file_type().is_symlink());
        assert_eq!(fs::read_to_string(&real).unwrap(), "via link");
        assert_eq!(fs::metadata(&real).unwrap().permissions().mode() & 0o777, 0o751);

        let hard = dir.path().join("hard.sh");
        fs::hard_link(&real, &hard).unwrap();
        save(&hard, &rope("shared"), Format::default()).unwrap();
        assert_eq!(fs::read_to_string(&real).unwrap(), "shared");
    }

    #[cfg(unix)]
    #[test]
    fn read_only_files_are_not_replaced() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("ro.txt");
        fs::write(&path, "keep").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o444)).unwrap();
        // Root may write anything; the property only holds for normal users.
        if OpenOptions::new().write(true).open(&path).is_ok() {
            return;
        }
        assert!(save(&path, &rope("clobber"), Format::default()).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), "keep");
    }

    #[test]
    fn external_changes_alter_the_stamp() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("f");
        let saved = save(&path, &rope("a"), Format::default()).unwrap();
        assert_eq!(stamp(&path).unwrap(), Some(saved.clone()));
        fs::write(&path, "changed by someone else").unwrap();
        assert_ne!(stamp(&path).unwrap(), Some(saved));
    }

    #[test]
    fn emergency_saves_never_overwrite() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("work.txt");
        let first = emergency_save(Some(&path), &rope("1"), Format::default()).unwrap();
        let second = emergency_save(Some(&path), &rope("2"), Format::default()).unwrap();
        assert_ne!(first, second);
        assert_eq!(fs::read_to_string(first).unwrap(), "1");
    }
}
