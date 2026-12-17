//! Archive extraction: the `extract` module on its own (detection, safe paths, every
//! format, passwords), then the engine unpacking finished packages. Archives are built in
//! the tests with the format crates' writers; RAR has committed fixtures (see
//! `fixtures/README.md`). Every wait is on events or observable state.

use std::path::{Path, PathBuf};

use ferrofetch_core::constants::{EXTRACT_BLOCK, EXTRACT_TEMP_SUFFIX};
use ferrofetch_core::extract::{
    detect_archives, extract, fault, safe_join, ArchiveKind, ArchiveSet, ExtractError, ExtractOutcome,
};
use tempfile::TempDir;
use tokio_util::sync::CancellationToken;

fn paths(dir: &Path, names: &[&str]) -> Vec<PathBuf> {
    names.iter().map(|n| dir.join(n)).collect()
}

/// The sets found, each as (kind, first file name, part file names).
fn found(sets: &[ArchiveSet]) -> Vec<(ArchiveKind, String, Vec<String>)> {
    let name = |p: &PathBuf| p.file_name().unwrap().to_string_lossy().into_owned();
    let mut out: Vec<_> =
        sets.iter().map(|s| (s.kind, name(&s.first), s.parts.iter().map(name).collect())).collect();
    out.sort_by(|a: &(ArchiveKind, String, Vec<String>), b| a.1.cmp(&b.1));
    out
}

fn strings(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

// ---------------------------------------------------------------- detection

#[test]
fn detects_sets() {
    let dir = Path::new("C:/dl");
    let files = paths(
        dir,
        &[
            "a.part2.rar",
            "a.part1.rar",
            "b.7z.002",
            "b.7z.001",
            "c.zip",
            "d.tar.gz",
            "e.bin.001",
            "e.bin.002",
            "readme.txt",
        ],
    );
    assert_eq!(
        found(&detect_archives(&files)),
        vec![
            (ArchiveKind::Rar, "a.part1.rar".into(), strings(&["a.part1.rar", "a.part2.rar"])),
            (ArchiveKind::SevenZ, "b.7z.001".into(), strings(&["b.7z.001", "b.7z.002"])),
            (ArchiveKind::Zip, "c.zip".into(), strings(&["c.zip"])),
            (ArchiveKind::TarGz, "d.tar.gz".into(), strings(&["d.tar.gz"])),
            (ArchiveKind::Split, "e.bin.001".into(), strings(&["e.bin.001", "e.bin.002"])),
        ]
    );
}

#[test]
fn a_missing_middle_part_returns_no_set() {
    let dir = Path::new("C:/dl");
    for names in [
        &["a.part1.rar", "a.part3.rar"][..],
        &["b.7z.001", "b.7z.003"][..],
        &["e.bin.001", "e.bin.003"][..],
        &["old.rar", "old.r01"][..],
        &["z.zip.001", "z.zip.003"][..],
    ] {
        assert_eq!(detect_archives(&paths(dir, names)), vec![], "{names:?}");
    }
}

#[test]
fn a_set_whose_first_part_is_missing_is_not_returned() {
    let dir = Path::new("C:/dl");
    for names in [
        &["a.part2.rar", "a.part3.rar"][..],
        &["b.7z.002"][..],
        &["e.bin.002", "e.bin.003"][..],
        &["old.r00", "old.r01"][..],
    ] {
        assert_eq!(detect_archives(&paths(dir, names)), vec![], "{names:?}");
    }
}

#[test]
fn detects_every_kind_by_name_in_any_letter_case() {
    let dir = Path::new("C:/dl");
    let files = paths(
        dir,
        &[
            "A.PART01.RAR",
            "a.part02.rar",
            "old.rar",
            "old.r00",
            "old.r01",
            "single.rar",
            "s.7z",
            "t.tar",
            "u.tgz",
            "v.tar.bz2",
            "w.tbz2",
            "x.tar.xz",
            "y.txz",
            "notes.txt.gz",
            "data.bz2",
            "log.xz",
            "z.zip.001",
            "z.zip.002",
        ],
    );
    assert_eq!(
        found(&detect_archives(&files)),
        vec![
            (ArchiveKind::Rar, "A.PART01.RAR".into(), strings(&["A.PART01.RAR", "a.part02.rar"])),
            (ArchiveKind::Bz2, "data.bz2".into(), strings(&["data.bz2"])),
            (ArchiveKind::Xz, "log.xz".into(), strings(&["log.xz"])),
            (ArchiveKind::Gz, "notes.txt.gz".into(), strings(&["notes.txt.gz"])),
            (ArchiveKind::Rar, "old.rar".into(), strings(&["old.rar", "old.r00", "old.r01"])),
            (ArchiveKind::SevenZ, "s.7z".into(), strings(&["s.7z"])),
            (ArchiveKind::Rar, "single.rar".into(), strings(&["single.rar"])),
            (ArchiveKind::Tar, "t.tar".into(), strings(&["t.tar"])),
            (ArchiveKind::TarGz, "u.tgz".into(), strings(&["u.tgz"])),
            (ArchiveKind::TarBz2, "v.tar.bz2".into(), strings(&["v.tar.bz2"])),
            (ArchiveKind::TarBz2, "w.tbz2".into(), strings(&["w.tbz2"])),
            (ArchiveKind::TarXz, "x.tar.xz".into(), strings(&["x.tar.xz"])),
            (ArchiveKind::TarXz, "y.txz".into(), strings(&["y.txz"])),
            (ArchiveKind::Zip, "z.zip.001".into(), strings(&["z.zip.001", "z.zip.002"])),
        ]
    );
}

#[test]
fn same_names_in_other_folders_are_other_archives() {
    // `two` has no first volume; `one` holds a complete one-volume set of its own.
    let files = vec![PathBuf::from("C:/one/a.part1.rar"), PathBuf::from("C:/two/a.part2.rar")];
    let sets = detect_archives(&files);
    assert_eq!(sets.len(), 1);
    assert_eq!(sets[0].parts, vec![PathBuf::from("C:/one/a.part1.rar")]);
}

#[test]
fn archive_stem_drops_archive_extensions_and_volume_markers() {
    use ferrofetch_core::extract::archive_stem;
    let dir = Path::new("C:/dl");
    let cases = [
        (&["My.Movie.part1.rar", "My.Movie.part2.rar"][..], "My.Movie"),
        (&["old.rar", "old.r00"][..], "old"),
        (&["b.7z.001"][..], "b"),
        (&["c.zip"][..], "c"),
        (&["d.tar.gz"][..], "d"),
        (&["u.tgz"][..], "u"),
        (&["e.bin.001", "e.bin.002"][..], "e.bin"),
        (&["notes.txt.gz"][..], "notes.txt"),
    ];
    for (names, stem) in cases {
        let sets = detect_archives(&paths(dir, names));
        assert_eq!(sets.len(), 1, "{names:?}");
        assert_eq!(archive_stem(&sets[0]), stem, "{names:?}");
    }
}

// ---------------------------------------------------------------- safe paths

#[test]
fn safe_join_blocks_escape() {
    let root = Path::new("C:/out");
    assert_eq!(safe_join(root, "..\\..\\evil.exe"), None);
    assert_eq!(safe_join(root, "/abs"), None);
    assert_eq!(safe_join(root, "C:\\x"), None);
    assert_eq!(safe_join(root, "dir/ok.txt"), Some(root.join("dir").join("ok.txt")));
}

#[test]
fn safe_join_rejects_every_way_out_and_every_reserved_name() {
    let root = Path::new("C:/out");
    for bad in [
        "../x",
        "a/../../x",
        "a/..",
        "a\\..\\..\\x",
        "\\abs",
        "\\\\server\\share\\x",
        "//server/share/x",
        "\\\\?\\C:\\x",
        "c:x",
        "D:/x",
        "a/C:/x",
        "file.txt:stream",
        "CON",
        "con.txt",
        "dir/NUL",
        "Com1.log",
        "LPT9",
        "CONIN$",
        "dir/conout$.txt",
        "aux.tar.gz",
        "trailing.",
        "dir./x",
        "space ",
        "dir /x",
        "",
        ".",
        "./",
        "a/<b",
        "a|b",
        "a?b",
        "a*b",
        "a\"b",
        "a\u{1}b",
    ] {
        assert_eq!(safe_join(root, bad), None, "{bad:?}");
    }
}

/// Names `sanitize_file_name` leaves alone but Windows reserves: the folder an archive
/// would get with one folder per archive is refused, so nothing can be made for it.
#[test]
fn reserved_archive_names_give_no_folder() {
    use ferrofetch_core::extract::output_name;
    let dir = Path::new("C:/dl");
    for name in ["COM\u{b9}.zip", "CONIN$.zip", "conout$.7z", "LPT\u{b3}.tar.gz"] {
        let set = the_set(&[dir.join(name)]);
        let folder = output_name(&set);
        assert_eq!(safe_join(dir, &folder), None, "{name} -> {folder}");
    }
}

#[test]
fn safe_join_normalises_harmless_names() {
    let root = Path::new("C:/out");
    let j = |parts: &[&str]| parts.iter().fold(root.to_path_buf(), |p, c| p.join(c));
    assert_eq!(safe_join(root, "a\\b\\c.txt"), Some(j(&["a", "b", "c.txt"])));
    assert_eq!(safe_join(root, "./a//b/./c.txt"), Some(j(&["a", "b", "c.txt"])));
    assert_eq!(safe_join(root, "dir/"), Some(j(&["dir"])));
    assert_eq!(safe_join(root, "console.txt"), Some(j(&["console.txt"])));
    assert_eq!(safe_join(root, "..hidden"), Some(j(&["..hidden"])));
    assert_eq!(safe_join(root, "COM10"), Some(j(&["COM10"])));
}

// ---------------------------------------------------------------- building archives

/// Test data whose bytes depend on their position, so a misplaced block shows.
fn data(len: usize, seed: u8) -> Vec<u8> {
    (0..len).map(|i| (i as u8).wrapping_mul(31).wrapping_add(seed)).collect()
}

/// Entries of the archives the format tests build: a small file, a nested one larger
/// than one copy block, and an empty one.
fn sample_entries() -> Vec<(String, Vec<u8>)> {
    vec![
        ("hello.txt".into(), b"hello archive".to_vec()),
        ("dir/sub/big.bin".into(), data(EXTRACT_BLOCK * 2 + 123, 7)),
        ("dir/empty.txt".into(), Vec::new()),
    ]
}

fn zip_bytes(entries: &[(String, Vec<u8>)], password: Option<&str>) -> Vec<u8> {
    use std::io::Write;
    use zip::write::SimpleFileOptions;
    let mut w = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for (name, bytes) in entries {
        let opts = SimpleFileOptions::default();
        match password {
            Some(pw) => w.start_file(name, opts.with_aes_encryption(zip::AesMode::Aes256, pw)).unwrap(),
            None => w.start_file(name, opts).unwrap(),
        }
        w.write_all(bytes).unwrap();
    }
    w.finish().unwrap().into_inner()
}

/// A zip with the legacy ZipCrypto encryption, whose header check lets about one wrong
/// password in 256 through.
fn zipcrypto_bytes(entries: &[(String, Vec<u8>)], password: &str) -> Vec<u8> {
    use std::io::Write;
    use zip::unstable::write::FileOptionsExt;
    use zip::write::SimpleFileOptions;
    let mut w = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for (name, bytes) in entries {
        let opts = SimpleFileOptions::default().with_deprecated_encryption(password.as_bytes()).unwrap();
        w.start_file(name, opts).unwrap();
        w.write_all(bytes).unwrap();
    }
    w.finish().unwrap().into_inner()
}

fn sevenz_bytes(entries: &[(String, Vec<u8>)], password: Option<&str>) -> Vec<u8> {
    use sevenz_rust2::encoder_options::AesEncoderOptions;
    use sevenz_rust2::{ArchiveEntry, ArchiveWriter, EncoderMethod};
    let mut w = ArchiveWriter::new(std::io::Cursor::new(Vec::new())).unwrap();
    if let Some(pw) = password {
        w.set_content_methods(vec![AesEncoderOptions::new(pw.into()).into(), EncoderMethod::LZMA2.into()]);
    }
    for (name, bytes) in entries {
        w.push_archive_entry(ArchiveEntry::new_file(name), Some(std::io::Cursor::new(bytes.clone()))).unwrap();
    }
    w.finish().unwrap().into_inner()
}

fn tar_header(size: usize) -> tar::Header {
    let mut h = tar::Header::new_gnu();
    h.set_size(size as u64);
    h.set_mode(0o644);
    h.set_entry_type(tar::EntryType::Regular);
    h
}

fn tar_bytes(entries: &[(String, Vec<u8>)]) -> Vec<u8> {
    let mut b = tar::Builder::new(Vec::new());
    for (name, bytes) in entries {
        let mut h = tar_header(bytes.len());
        b.append_data(&mut h, name, bytes.as_slice()).unwrap();
    }
    b.into_inner().unwrap()
}

/// A tar entry whose stored name the builder would refuse (`..`, absolute ...), written
/// into the header by hand as a crafted archive would have it.
fn append_raw_tar_entry(b: &mut tar::Builder<Vec<u8>>, raw_name: &str, bytes: &[u8]) {
    let mut h = tar_header(bytes.len());
    let name = &mut h.as_old_mut().name;
    name.fill(0);
    name[..raw_name.len()].copy_from_slice(raw_name.as_bytes());
    h.set_cksum();
    b.append(&h, bytes).unwrap();
}

fn gz(bytes: &[u8]) -> Vec<u8> {
    use std::io::Write;
    let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    e.write_all(bytes).unwrap();
    e.finish().unwrap()
}

fn bz2(bytes: &[u8]) -> Vec<u8> {
    use std::io::Write;
    let mut e = bzip2::write::BzEncoder::new(Vec::new(), bzip2::Compression::default());
    e.write_all(bytes).unwrap();
    e.finish().unwrap()
}

fn xz(bytes: &[u8]) -> Vec<u8> {
    use std::io::Write;
    /// A middling preset: fast to build, still a real xz stream.
    const XZ_PRESET: u32 = 6;
    let mut e = xz2::write::XzEncoder::new(Vec::new(), XZ_PRESET);
    e.write_all(bytes).unwrap();
    e.finish().unwrap()
}

/// Writes `bytes` cut into `pieces` volumes named `name.001`, `name.002` ...
fn write_pieces(dir: &Path, name: &str, bytes: &[u8], pieces: usize) -> Vec<PathBuf> {
    let size = bytes.len().div_ceil(pieces);
    bytes
        .chunks(size)
        .enumerate()
        .map(|(i, chunk)| {
            let path = dir.join(format!("{name}.{:03}", i + 1));
            std::fs::write(&path, chunk).unwrap();
            path
        })
        .collect()
}

/// The one set `detect_archives` finds among `files`.
fn the_set(files: &[PathBuf]) -> ArchiveSet {
    let mut sets = detect_archives(files);
    assert_eq!(sets.len(), 1, "{files:?}");
    sets.remove(0)
}

fn write_archive(dir: &Path, name: &str, bytes: &[u8]) -> ArchiveSet {
    let path = dir.join(name);
    std::fs::write(&path, bytes).unwrap();
    the_set(&[path])
}

struct Dirs {
    _tmp: TempDir,
    archives: PathBuf,
    out: PathBuf,
}

fn dirs() -> Dirs {
    let tmp = TempDir::new().unwrap();
    let archives = tmp.path().join("archives");
    std::fs::create_dir_all(&archives).unwrap();
    let out = tmp.path().join("out");
    Dirs { archives, out, _tmp: tmp }
}

async fn unpack(set: &ArchiveSet, target: &Path, passwords: &[&str], overwrite: bool) -> Result<ExtractOutcome, ExtractError> {
    let passwords: Vec<String> = passwords.iter().map(|p| p.to_string()).collect();
    extract(set, target, &passwords, overwrite, |_| {}, CancellationToken::new()).await
}

/// Every file under `dir`, as `/`-separated relative paths with their contents.
fn tree(dir: &Path) -> Vec<(String, Vec<u8>)> {
    fn walk(root: &Path, dir: &Path, out: &mut Vec<(String, Vec<u8>)>) {
        let Ok(entries) = std::fs::read_dir(dir) else { return };
        for e in entries {
            let path = e.unwrap().path();
            if path.is_dir() {
                walk(root, &path, out);
            } else {
                let rel = path.strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/");
                out.push((rel, std::fs::read(&path).unwrap()));
            }
        }
    }
    let mut out = Vec::new();
    walk(dir, dir, &mut out);
    out.sort();
    out
}

fn sorted(mut v: Vec<(String, Vec<u8>)>) -> Vec<(String, Vec<u8>)> {
    v.sort();
    v
}

/// The format test: everything in `entries` is in `out` with its bytes, nothing else,
/// and the outcome names exactly those files.
fn assert_unpacked(out: &Path, outcome: &ExtractOutcome, entries: &[(String, Vec<u8>)]) {
    assert_eq!(tree(out), sorted(entries.to_vec()));
    let mut files: Vec<String> = outcome
        .files
        .iter()
        .map(|f| f.strip_prefix(out).unwrap().to_string_lossy().replace('\\', "/"))
        .collect();
    files.sort();
    let mut expected: Vec<String> = entries.iter().map(|(n, _)| n.clone()).collect();
    expected.sort();
    assert_eq!(files, expected);
    assert!(outcome.skipped_unsafe.is_empty());
    assert_eq!(outcome.password_used, None);
}

// ---------------------------------------------------------------- one test per format

#[tokio::test]
async fn extracts_zip() {
    let d = dirs();
    let entries = sample_entries();
    let set = write_archive(&d.archives, "a.zip", &zip_bytes(&entries, None));
    let outcome = unpack(&set, &d.out, &[], false).await.unwrap();
    assert_unpacked(&d.out, &outcome, &entries);
}

#[tokio::test]
async fn extracts_zip_in_numbered_pieces() {
    let d = dirs();
    let entries = sample_entries();
    let parts = write_pieces(&d.archives, "a.zip", &zip_bytes(&entries, None), 3);
    let set = the_set(&parts);
    assert_eq!(set.kind, ArchiveKind::Zip);
    let outcome = unpack(&set, &d.out, &[], false).await.unwrap();
    assert_unpacked(&d.out, &outcome, &entries);
}

#[tokio::test]
async fn extracts_sevenz() {
    let d = dirs();
    let entries = sample_entries();
    let set = write_archive(&d.archives, "a.7z", &sevenz_bytes(&entries, None));
    let outcome = unpack(&set, &d.out, &[], false).await.unwrap();
    assert_unpacked(&d.out, &outcome, &entries);
}

#[tokio::test]
async fn extracts_sevenz_in_numbered_volumes() {
    let d = dirs();
    let entries = sample_entries();
    let parts = write_pieces(&d.archives, "a.7z", &sevenz_bytes(&entries, None), 3);
    let set = the_set(&parts);
    assert_eq!(set.kind, ArchiveKind::SevenZ);
    let outcome = unpack(&set, &d.out, &[], false).await.unwrap();
    assert_unpacked(&d.out, &outcome, &entries);
}

#[tokio::test]
async fn extracts_tar() {
    let d = dirs();
    let entries = sample_entries();
    let set = write_archive(&d.archives, "a.tar", &tar_bytes(&entries));
    let outcome = unpack(&set, &d.out, &[], false).await.unwrap();
    assert_unpacked(&d.out, &outcome, &entries);
}

#[tokio::test]
async fn extracts_tar_gz() {
    let d = dirs();
    let entries = sample_entries();
    for name in ["a.tar.gz", "b.tgz"] {
        let out = d.out.join(name);
        let set = write_archive(&d.archives, name, &gz(&tar_bytes(&entries)));
        assert_eq!(set.kind, ArchiveKind::TarGz);
        let outcome = unpack(&set, &out, &[], false).await.unwrap();
        assert_unpacked(&out, &outcome, &entries);
    }
}

#[tokio::test]
async fn extracts_tar_bz2() {
    let d = dirs();
    let entries = sample_entries();
    for name in ["a.tar.bz2", "b.tbz2"] {
        let out = d.out.join(name);
        let set = write_archive(&d.archives, name, &bz2(&tar_bytes(&entries)));
        assert_eq!(set.kind, ArchiveKind::TarBz2);
        let outcome = unpack(&set, &out, &[], false).await.unwrap();
        assert_unpacked(&out, &outcome, &entries);
    }
}

#[tokio::test]
async fn extracts_tar_xz() {
    let d = dirs();
    let entries = sample_entries();
    for name in ["a.tar.xz", "b.txz"] {
        let out = d.out.join(name);
        let set = write_archive(&d.archives, name, &xz(&tar_bytes(&entries)));
        assert_eq!(set.kind, ArchiveKind::TarXz);
        let outcome = unpack(&set, &out, &[], false).await.unwrap();
        assert_unpacked(&out, &outcome, &entries);
    }
}

/// A single compressed file unpacks to its name without the compression extension.
async fn single_file(name: &str, kind: ArchiveKind, compress: fn(&[u8]) -> Vec<u8>) {
    let d = dirs();
    let body = data(EXTRACT_BLOCK + 17, 3);
    let set = write_archive(&d.archives, name, &compress(&body));
    assert_eq!(set.kind, kind);
    let outcome = unpack(&set, &d.out, &[], false).await.unwrap();
    assert_unpacked(&d.out, &outcome, &[("notes.txt".into(), body)]);
}

#[tokio::test]
async fn extracts_gz() {
    single_file("notes.txt.gz", ArchiveKind::Gz, gz).await;
}

#[tokio::test]
async fn extracts_bz2() {
    single_file("notes.txt.bz2", ArchiveKind::Bz2, bz2).await;
}

#[tokio::test]
async fn extracts_xz() {
    single_file("notes.txt.xz", ArchiveKind::Xz, xz).await;
}

/// Names in `dir` that are not in `before`.
fn new_names(dir: &Path, before: &[String]) -> Vec<String> {
    names_in(dir).into_iter().filter(|n| !before.contains(n)).collect()
}

/// A single compressed file or a split set whose output name would be `..` or end in a
/// dot is written under the cleaned name inside the target, never beside it.
#[tokio::test]
async fn dotted_output_names_are_cleaned_and_stay_inside() {
    let body = b"dotted".to_vec();
    for (names, written) in [
        (vec!["...gz"], "download"),
        (vec!["x..gz"], "x"),
        (vec!["...001", "...002"], "download"),
        (vec!["x..001"], "x"),
    ] {
        let d = dirs();
        let set = if names[0].ends_with(".gz") {
            write_archive(&d.archives, names[0], &gz(&body))
        } else {
            let paths: Vec<PathBuf> = names
                .iter()
                .enumerate()
                .map(|(i, n)| {
                    let p = d.archives.join(n);
                    std::fs::write(&p, &body[i * 3..(i * 3 + 3).min(body.len())]).unwrap();
                    p
                })
                .collect();
            the_set(&paths)
        };
        let parent = d.out.parent().unwrap().to_path_buf();
        let before = names_in(&parent);
        let outcome = unpack(&set, &d.out, &[], false).await.unwrap();
        assert!(outcome.skipped_unsafe.is_empty(), "{names:?}: {:?}", outcome.skipped_unsafe);
        // A lone first piece holds only its own three bytes.
        let expected = if names == ["x..001"] { body[..3].to_vec() } else { body.clone() };
        assert_eq!(tree(&d.out), vec![(written.to_string(), expected)], "{names:?}");
        assert_eq!(new_names(&parent, &before), vec!["out".to_string()], "{names:?}: nothing beside the target");
    }
}

#[tokio::test]
async fn split_files_are_joined() {
    let d = dirs();
    let body = data(EXTRACT_BLOCK * 3 + 5, 9);
    let parts = write_pieces(&d.archives, "movie.mkv", &body, 4);
    let set = the_set(&parts);
    assert_eq!(set.kind, ArchiveKind::Split);
    assert_eq!(set.parts.len(), 4);
    let outcome = unpack(&set, &d.out, &[], false).await.unwrap();
    assert_unpacked(&d.out, &outcome, &[("movie.mkv".into(), body)]);
}

/// A real RAR archive (from the unrar crate's own test data, see `fixtures/README.md`).
#[tokio::test]
async fn extracts_rar() {
    let d = dirs();
    let set = the_set(&[fixture("unrar-crate-version.rar")]);
    assert_eq!(set.kind, ArchiveKind::Rar);
    let outcome = unpack(&set, &d.out, &[], false).await.unwrap();
    assert_unpacked(&d.out, &outcome, &[("VERSION".into(), b"unrar-0.4.0".to_vec())]);
}

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests").join("fixtures").join(name)
}

/// The fixtures the brief asks for need an archiver that can write RAR; none is installed
/// on the machine these tests were written on (see `fixtures/README.md`).
const NO_RAR_FIXTURE: &str = "needs tests/fixtures/plain.rar, made with an archiver that writes RAR";
const NO_TWO_PART_FIXTURE: &str =
    "needs tests/fixtures/two.part1.rar and two.part2.rar, made with an archiver that writes RAR";

#[tokio::test]
#[ignore = "needs tests/fixtures/plain.rar, made with an archiver that writes RAR"]
async fn extracts_rar_plain_fixture() {
    let d = dirs();
    let path = fixture("plain.rar");
    assert!(path.exists(), "{NO_RAR_FIXTURE}");
    let set = the_set(&[path]);
    let outcome = unpack(&set, &d.out, &[], false).await.unwrap();
    assert_eq!(tree(&d.out), vec![("plain.txt".to_string(), b"plain rar".to_vec())]);
    assert_eq!(outcome.files.len(), 1);
}

#[tokio::test]
#[ignore = "needs tests/fixtures/two.part1.rar and two.part2.rar, made with an archiver that writes RAR"]
async fn extracts_rar_in_two_parts() {
    let d = dirs();
    let parts = vec![fixture("two.part1.rar"), fixture("two.part2.rar")];
    assert!(parts.iter().all(|p| p.exists()), "{NO_TWO_PART_FIXTURE}");
    let set = the_set(&parts);
    assert_eq!(set.parts.len(), 2);
    let outcome = unpack(&set, &d.out, &[], false).await.unwrap();
    assert_eq!(tree(&d.out).len(), 1);
    assert_eq!(outcome.files.len(), 1);
}

// ---------------------------------------------------------------- unsafe entries

/// Names a crafted archive can carry to write outside the target folder.
const ESCAPES: &[&str] = &["../evil.txt", "..\\evil2.txt", "dir/../../evil3.txt", "C:/evil4.txt", "/evil5.txt", "CON.txt"];

fn with_escapes() -> Vec<(String, Vec<u8>)> {
    let mut entries = vec![("ok.txt".to_string(), b"fine".to_vec())];
    entries.extend(ESCAPES.iter().map(|n| (n.to_string(), b"evil".to_vec())));
    entries
}

/// Nothing outside `out` appeared, and `out` holds only `ok.txt`.
fn assert_only_ok(d: &Dirs, outcome: &ExtractOutcome, expected_unsafe: &[&str]) {
    assert_eq!(tree(&d.out), vec![("ok.txt".to_string(), b"fine".to_vec())]);
    let parent = d.out.parent().unwrap();
    for n in ["evil.txt", "evil2.txt", "evil3.txt", "evil5.txt"] {
        assert!(!parent.join(n).exists(), "{n}");
        assert!(!d.archives.join(n).exists(), "{n}");
    }
    assert!(!Path::new("C:/evil4.txt").exists());
    let mut got = outcome.skipped_unsafe.clone();
    got.sort();
    let mut want: Vec<String> = expected_unsafe.iter().map(|s| s.to_string()).collect();
    want.sort();
    assert_eq!(got, want);
}

#[tokio::test]
async fn zip_slip_entry_is_skipped_and_reported() {
    let d = dirs();
    let set = write_archive(&d.archives, "slip.zip", &zip_bytes(&with_escapes(), None));
    let outcome = unpack(&set, &d.out, &[], false).await.unwrap();
    assert_only_ok(&d, &outcome, ESCAPES);
}

#[tokio::test]
async fn sevenz_slip_entry_is_skipped_and_reported() {
    let d = dirs();
    let set = write_archive(&d.archives, "slip.7z", &sevenz_bytes(&with_escapes(), None));
    let outcome = unpack(&set, &d.out, &[], false).await.unwrap();
    assert_only_ok(&d, &outcome, ESCAPES);
}

#[tokio::test]
async fn tar_slip_and_link_entries_are_skipped_and_reported() {
    let d = dirs();
    let mut b = tar::Builder::new(Vec::new());
    let mut h = tar_header(4);
    b.append_data(&mut h, "ok.txt", &b"fine"[..]).unwrap();
    for name in ESCAPES {
        append_raw_tar_entry(&mut b, name, b"evil");
    }
    let mut link = tar_header(0);
    link.set_entry_type(tar::EntryType::Symlink);
    b.append_link(&mut link, "link", "../outside").unwrap();
    let mut hard = tar_header(0);
    hard.set_entry_type(tar::EntryType::Link);
    b.append_link(&mut hard, "hard", "ok.txt").unwrap();
    let set = write_archive(&d.archives, "slip.tar", &b.into_inner().unwrap());
    let outcome = unpack(&set, &d.out, &[], false).await.unwrap();
    let mut expected: Vec<&str> = ESCAPES.to_vec();
    expected.extend(["link", "hard"]);
    assert_only_ok(&d, &outcome, &expected);
}

/// `tar -C dir .` stores the folder itself as `./`; that is not unsafe, and files below
/// it land in the target. A zip folder written with a backslash is a folder too.
#[tokio::test]
async fn entries_naming_the_target_itself_are_harmless() {
    let d = dirs();
    let mut b = tar::Builder::new(Vec::new());
    let mut dir = tar_header(0);
    dir.set_entry_type(tar::EntryType::Directory);
    b.append_data(&mut dir, "./", &b""[..]).unwrap();
    let mut file = tar_header(4);
    b.append_data(&mut file, "./a.txt", &b"aaaa"[..]).unwrap();
    let set = write_archive(&d.archives, "dot.tar", &b.into_inner().unwrap());
    let out = d.out.join("tar");
    let outcome = unpack(&set, &out, &[], false).await.unwrap();
    assert!(outcome.skipped_unsafe.is_empty(), "{:?}", outcome.skipped_unsafe);
    assert_eq!(tree(&out), vec![("a.txt".to_string(), b"aaaa".to_vec())]);

    let entries = vec![("sub\\".to_string(), Vec::new()), ("sub\\b.txt".to_string(), b"b".to_vec())];
    let set = write_archive(&d.archives, "back.zip", &zip_bytes(&entries, None));
    let out = d.out.join("zip");
    let outcome = unpack(&set, &out, &[], false).await.unwrap();
    assert!(outcome.skipped_unsafe.is_empty(), "{:?}", outcome.skipped_unsafe);
    assert_eq!(tree(&out), vec![("sub/b.txt".to_string(), b"b".to_vec())]);
}

#[tokio::test]
async fn zip_symlink_entry_is_skipped_and_reported() {
    use std::io::Write;
    use zip::write::SimpleFileOptions;
    let d = dirs();
    let mut w = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    w.start_file("ok.txt", SimpleFileOptions::default()).unwrap();
    w.write_all(b"fine").unwrap();
    w.add_symlink("link", "../outside", SimpleFileOptions::default()).unwrap();
    let set = write_archive(&d.archives, "link.zip", &w.finish().unwrap().into_inner());
    let outcome = unpack(&set, &d.out, &[], false).await.unwrap();
    assert_only_ok(&d, &outcome, &["link"]);
}

/// A junction already in the target folder must not be written through, even though the
/// entry's name itself is harmless.
#[cfg(windows)]
#[tokio::test]
async fn entry_through_an_existing_junction_is_refused() {
    let d = dirs();
    let outside = d.archives.join("outside");
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::create_dir_all(&d.out).unwrap();
    let junction = d.out.join("link");
    let made = std::process::Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(&junction)
        .arg(&outside)
        .output()
        .unwrap();
    assert!(made.status.success(), "{made:?}");
    let entries = vec![("ok.txt".to_string(), b"fine".to_vec()), ("link/x.txt".to_string(), b"evil".to_vec())];
    let set = write_archive(&d.archives, "j.zip", &zip_bytes(&entries, None));
    let outcome = unpack(&set, &d.out, &[], false).await.unwrap();
    assert_eq!(outcome.skipped_unsafe, vec!["link/x.txt".to_string()]);
    assert!(!outside.join("x.txt").exists());
    assert!(d.out.join("ok.txt").exists());
}

// ---------------------------------------------------------------- existing files, damage, cancel

#[tokio::test]
async fn overwrite_false_keeps_existing() {
    let d = dirs();
    let entries = vec![("keep.txt".to_string(), b"from archive".to_vec()), ("new.txt".to_string(), b"new".to_vec())];
    let set = write_archive(&d.archives, "a.zip", &zip_bytes(&entries, None));
    std::fs::create_dir_all(&d.out).unwrap();
    std::fs::write(d.out.join("keep.txt"), b"mine").unwrap();
    let outcome = unpack(&set, &d.out, &[], false).await.unwrap();
    assert_eq!(std::fs::read(d.out.join("keep.txt")).unwrap(), b"mine");
    assert_eq!(std::fs::read(d.out.join("new.txt")).unwrap(), b"new");
    // Kept, not unsafe; and not written.
    assert!(outcome.skipped_unsafe.is_empty());
    assert_eq!(outcome.files, vec![d.out.join("new.txt")]);
}

#[tokio::test]
async fn overwrite_true_replaces_existing() {
    let d = dirs();
    let entries = vec![("keep.txt".to_string(), b"from archive".to_vec())];
    for (name, bytes) in [
        ("a.zip", zip_bytes(&entries, None)),
        ("a.7z", sevenz_bytes(&entries, None)),
        ("a.tar", tar_bytes(&entries)),
    ] {
        let out = d.out.join(name);
        std::fs::create_dir_all(&out).unwrap();
        std::fs::write(out.join("keep.txt"), b"mine").unwrap();
        let set = write_archive(&d.archives, name, &bytes);
        let outcome = unpack(&set, &out, &[], true).await.unwrap();
        assert_eq!(std::fs::read(out.join("keep.txt")).unwrap(), b"from archive", "{name}");
        assert_eq!(outcome.files, vec![out.join("keep.txt")], "{name}");
    }
}

#[tokio::test]
async fn a_damaged_archive_is_corrupt_and_leaves_no_partial_file() {
    let d = dirs();
    let entries = vec![("big.bin".to_string(), data(EXTRACT_BLOCK * 4, 1))];
    for (name, mut bytes) in [
        ("bad.zip", zip_bytes(&entries, None)),
        ("bad.7z", sevenz_bytes(&entries, None)),
        ("bad.tar.gz", gz(&tar_bytes(&entries))),
        ("bad.txt.xz", xz(&entries[0].1)),
    ] {
        let out = d.out.join(name);
        // Damage the middle of the compressed data, after any header.
        let at = bytes.len() / 2;
        for b in &mut bytes[at..at + 64] {
            *b ^= 0x5a;
        }
        let set = write_archive(&d.archives, name, &bytes);
        let err = unpack(&set, &out, &[], false).await.unwrap_err();
        assert!(matches!(err, ExtractError::Corrupt(_)), "{name}: {err:?}");
        assert_eq!(tree(&out), vec![], "{name}");
    }
}

#[tokio::test]
async fn a_missing_target_folder_is_created() {
    let d = dirs();
    let entries = vec![("a.txt".to_string(), b"a".to_vec())];
    let set = write_archive(&d.archives, "a.zip", &zip_bytes(&entries, None));
    let deep = d.out.join("x").join("y");
    unpack(&set, &deep, &[], false).await.unwrap();
    assert_eq!(std::fs::read(deep.join("a.txt")).unwrap(), b"a");
}

#[tokio::test]
async fn progress_rises_to_one_hundred() {
    let d = dirs();
    let entries = vec![("big.bin".to_string(), data(EXTRACT_BLOCK * 8, 2))];
    let set = write_archive(&d.archives, "p.zip", &zip_bytes(&entries, None));
    let seen = std::sync::Mutex::new(Vec::new());
    extract(&set, &d.out, &[], false, |p| seen.lock().unwrap().push(p), CancellationToken::new())
        .await
        .unwrap();
    let seen = seen.into_inner().unwrap();
    assert_eq!(seen.last(), Some(&100), "{seen:?}");
    assert!(seen.windows(2).all(|w| w[0] < w[1]), "each percent once, rising: {seen:?}");
}

/// Longest any single wait may take before the test fails.
const WAIT: std::time::Duration = std::time::Duration::from_secs(10);

async fn reached(hold: &fault::HoldGuard) {
    tokio::time::timeout(WAIT, hold.reached()).await.expect("the extraction never reached the hold");
}

/// Names in `dir` (not recursive).
fn names_in(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir)
        .map(|r| r.map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect())
        .unwrap_or_default();
    v.sort();
    v
}

/// Cancelled while an entry is half written: the finished entry stays, the half-written
/// one leaves nothing behind, under its final name or its temporary one.
#[tokio::test]
async fn cancel_mid_entry_leaves_no_partial_file() {
    for name in ["c.zip", "c.7z", "c.tar", "c.bin.001"] {
        let d = dirs();
        let entries = vec![("a-small.txt".to_string(), b"small".to_vec()), ("b-big.bin".to_string(), data(EXTRACT_BLOCK * 4, 5))];
        let set = match name {
            "c.zip" => write_archive(&d.archives, name, &zip_bytes(&entries, None)),
            "c.7z" => write_archive(&d.archives, name, &sevenz_bytes(&entries, None)),
            "c.tar" => write_archive(&d.archives, name, &tar_bytes(&entries)),
            _ => the_set(&write_pieces(&d.archives, "c.bin", &entries[1].1, 2)),
        };
        let hold = fault::hold_after_first_block(&set.first);
        let cancel = CancellationToken::new();
        let (s, out, c) = (set.clone(), d.out.clone(), cancel.clone());
        let task = tokio::spawn(async move { extract(&s, &out, &[], false, |_| {}, c).await });
        reached(&hold).await;
        let big = if name == "c.bin.001" { "c.bin" } else { "b-big.bin" };
        let during = names_in(&d.out);
        assert!(!during.contains(&big.to_string()), "{name}: {during:?}");
        assert!(during.iter().any(|n| n.ends_with(EXTRACT_TEMP_SUFFIX)), "{name}: {during:?}");
        cancel.cancel();
        assert_eq!(task.await.unwrap(), Err(ExtractError::Cancelled), "{name}");
        let after = names_in(&d.out);
        assert!(!after.iter().any(|n| n == big || n.ends_with(EXTRACT_TEMP_SUFFIX)), "{name}: {after:?}");
        if name != "c.bin.001" {
            assert_eq!(std::fs::read(d.out.join("a-small.txt")).unwrap(), b"small", "{name}");
        }
    }
}

/// Dropping the future stops the work too, and cleans up the same way.
#[tokio::test]
async fn dropping_the_extraction_stops_it() {
    let d = dirs();
    let entries = vec![("big.bin".to_string(), data(EXTRACT_BLOCK * 4, 5))];
    let set = write_archive(&d.archives, "d.zip", &zip_bytes(&entries, None));
    let hold = fault::hold_after_first_block(&set.first);
    let (s, out) = (set.clone(), d.out.clone());
    let task = tokio::spawn(async move { extract(&s, &out, &[], false, |_| {}, CancellationToken::new()).await });
    reached(&hold).await;
    task.abort();
    let _ = task.await;
    // The blocking side notices the drop at its next block; wait for its clean-up.
    let deadline = std::time::Instant::now() + WAIT;
    while !names_in(&d.out).is_empty() {
        assert!(std::time::Instant::now() < deadline, "left behind: {:?}", names_in(&d.out));
        tokio::task::yield_now().await;
    }
}

// ---------------------------------------------------------------- passwords

fn secret_entries() -> Vec<(String, Vec<u8>)> {
    vec![("secret.txt".into(), b"the secret".to_vec()), ("more/data.bin".into(), data(EXTRACT_BLOCK + 9, 4))]
}

#[test]
fn password_candidates_put_the_package_first_and_try_each_once() {
    use ferrofetch_core::extract::password_candidates;
    let saved = strings(&["a", "pkg", "", "b", "a"]);
    assert_eq!(password_candidates(Some("pkg"), &saved), strings(&["pkg", "a", "b"]));
    assert_eq!(password_candidates(None, &saved), strings(&["a", "pkg", "b"]));
    assert_eq!(password_candidates(Some(""), &[]), Vec::<String>::new());
}

#[tokio::test]
async fn tries_password_list() {
    let d = dirs();
    let entries = secret_entries();
    for (name, bytes) in [
        ("aes.zip", zip_bytes(&entries, Some("third"))),
        ("crypto.zip", zipcrypto_bytes(&entries, "third")),
        ("enc.7z", sevenz_bytes(&entries, Some("third"))),
    ] {
        let out = d.out.join(name);
        let set = write_archive(&d.archives, name, &bytes);
        let outcome = unpack(&set, &out, &["first", "second", "third", "fourth"], false).await.unwrap();
        assert_eq!(outcome.password_used.as_deref(), Some("third"), "{name}");
        assert_eq!(tree(&out), sorted(entries.clone()), "{name}");
    }
}

#[tokio::test]
async fn no_password_fits_is_needs_password() {
    let d = dirs();
    let entries = secret_entries();
    for (name, bytes) in [
        ("aes.zip", zip_bytes(&entries, Some("right"))),
        ("crypto.zip", zipcrypto_bytes(&entries, "right")),
        ("enc.7z", sevenz_bytes(&entries, Some("right"))),
    ] {
        let set = write_archive(&d.archives, name, &bytes);
        for tried in [&[][..], &["wrong", "also wrong"][..]] {
            let out = d.out.join(name);
            let err = unpack(&set, &out, tried, false).await.unwrap_err();
            assert_eq!(err, ExtractError::NeedsPassword, "{name} {tried:?}");
            assert_eq!(tree(&out), vec![], "{name}: nothing is written");
        }
    }
}

/// ZipCrypto's header check lets about one wrong password in 256 through; hundreds of
/// wrong ones before the right one make sure such a false pass is caught by the full
/// decode and the next password is still tried.
#[tokio::test]
async fn wrong_zipcrypto_passwords_that_pass_the_header_check_are_caught() {
    let d = dirs();
    let entries = secret_entries();
    let set = write_archive(&d.archives, "crypto.zip", &zipcrypto_bytes(&entries, "right"));
    let mut tried: Vec<String> = (0..1000).map(|i| format!("wrong-{i}")).collect();
    tried.push("right".into());
    let outcome = extract(&set, &d.out, &tried, false, |_| {}, CancellationToken::new()).await.unwrap();
    assert_eq!(outcome.password_used.as_deref(), Some("right"));
    assert_eq!(tree(&d.out), sorted(entries));
}

#[tokio::test]
async fn an_unencrypted_archive_ignores_the_passwords() {
    let d = dirs();
    let entries = vec![("a.txt".to_string(), b"a".to_vec())];
    let set = write_archive(&d.archives, "plain.zip", &zip_bytes(&entries, None));
    let outcome = unpack(&set, &d.out, &["unused"], false).await.unwrap();
    assert_eq!(outcome.password_used, None);
}

/// A real encrypted RAR (from the unrar crate's test data; its password is `unrar`).
#[tokio::test]
async fn rar_passwords_are_tried_in_order() {
    let d = dirs();
    let set = the_set(&[fixture("unrar-crate-crypted.rar")]);
    assert_eq!(unpack(&set, &d.out.join("none"), &[], false).await.unwrap_err(), ExtractError::NeedsPassword);
    assert_eq!(
        unpack(&set, &d.out.join("wrong"), &["nope", "nah"], false).await.unwrap_err(),
        ExtractError::NeedsPassword
    );
    assert_eq!(tree(&d.out), vec![]);
    let out = d.out.join("right");
    let outcome = unpack(&set, &out, &["nope", "unrar", "later"], false).await.unwrap();
    assert_eq!(outcome.password_used.as_deref(), Some("unrar"));
    assert_eq!(tree(&out), vec![(".gitignore".to_string(), b"target\nCargo.lock\n".to_vec())]);
}

#[tokio::test]
#[ignore = "needs tests/fixtures/secret.rar (password `secret`), made with an archiver that writes RAR"]
async fn rar_password_secret_fixture() {
    let d = dirs();
    let path = fixture("secret.rar");
    assert!(path.exists(), "needs tests/fixtures/secret.rar");
    let set = the_set(&[path]);
    assert_eq!(unpack(&set, &d.out, &["wrong"], false).await.unwrap_err(), ExtractError::NeedsPassword);
    let outcome = unpack(&set, &d.out, &["wrong", "secret"], false).await.unwrap();
    assert_eq!(outcome.password_used.as_deref(), Some("secret"));
}

// ================================================================ the engine

mod engine {
    use super::*;

    use std::sync::Arc;

    use ferrofetch_core::engine::{Engine, EngineConfig};
    use ferrofetch_core::plugins::Registry;
    use ferrofetch_core::storage::MemorySecrets;
    use ferrofetch_shared::{
        AddLinksRequest, EngineEvent, ExtractState, ExtractTarget, LinkInfo, LinkState, ListKind, Notice,
        MoveTarget, PackageInfo, PackagePatch, Priority, PromptAnswer, PromptKind, RemoveMode, Selection, Settings, Snapshot, UserPrompt,
    };
    use ferrofetch_testserver::{Behaviour, TestServer};
    use tokio::sync::broadcast::error::RecvError;
    use tokio::sync::broadcast::Receiver;

    pub(super) struct H {
        pub engine: Engine,
        pub rx: Receiver<EngineEvent>,
        pub server: TestServer,
        pub data: TempDir,
        pub downloads: PathBuf,
    }

    fn config(data: &Path, downloads: &Path) -> EngineConfig {
        EngineConfig {
            data_dir: data.to_path_buf(),
            default_download_dir: downloads.to_path_buf(),
            secrets: Arc::new(MemorySecrets::default()),
            retry_scale_ms: Some(10),
            registry: Arc::new(Registry::with_builtin()),
        }
    }

    pub(super) async fn harness() -> H {
        let data = TempDir::new().unwrap();
        let downloads = data.path().join("downloads");
        let engine = Engine::open(config(&data.path().join("engine"), &downloads)).await.unwrap();
        let rx = engine.subscribe();
        let h = H { engine, rx, server: TestServer::start().await, data, downloads };
        h.settings(|s| {
            s.general.max_chunks = 1;
            // Links go straight to Downloads once checked.
            s.grabber.auto_add = true;
        })
        .await;
        h
    }

    impl H {
        pub async fn settings(&self, f: impl FnOnce(&mut Settings)) {
            let mut s = self.engine.snapshot().await.settings;
            f(&mut s);
            self.engine.update_settings(s).await.unwrap();
        }

        /// Serves `bytes` as `/name`; the downloaded file is `name`.
        pub fn serve(&self, name: &str, bytes: Vec<u8>) -> String {
            self.server.add_file(&format!("/{name}"), bytes, Behaviour::default())
        }

        /// Adds the files as one package in Downloads; returns it with its links.
        pub async fn add(
            &mut self,
            package: &str,
            urls: &[String],
            password: Option<&str>,
            auto_extract: Option<bool>,
        ) -> (PackageInfo, Vec<LinkInfo>) {
            let req = AddLinksRequest {
                text: urls.join("\n"),
                save_to: None,
                package_name: Some(package.to_string()),
                archive_password: password.map(str::to_string),
                priority: Priority::Default,
                auto_extract,
                auto_start: false,
            };
            self.engine.add_links(req).await.unwrap();
            let wanted: Vec<String> = urls.to_vec();
            let snap = self
                .until("the links in Downloads", |s| {
                    wanted.iter().all(|u| {
                        s.links.iter().any(|l| {
                            &l.url == u
                                && s.packages.iter().any(|p| p.id == l.package_id && p.list == ListKind::Downloads)
                        })
                    })
                })
                .await;
            let p = snap
                .packages
                .iter()
                .find(|p| p.name == package && p.list == ListKind::Downloads)
                .unwrap()
                .clone();
            let links = p.links.iter().map(|id| snap.links.iter().find(|l| l.id == *id).unwrap().clone()).collect();
            (p, links)
        }

        /// The first snapshot for which `f` holds, checked again after every event.
        pub async fn until(&mut self, what: &str, f: impl Fn(&Snapshot) -> bool) -> Snapshot {
            let deadline = tokio::time::Instant::now() + WAIT;
            loop {
                let snap = self.engine.snapshot().await;
                if f(&snap) {
                    return snap;
                }
                match tokio::time::timeout_at(deadline, self.rx.recv()).await {
                    Ok(Ok(_)) | Ok(Err(RecvError::Lagged(_))) => {}
                    Ok(Err(RecvError::Closed)) => panic!("event stream closed waiting for {what}"),
                    Err(_) => panic!("timed out waiting for {what}; packages: {:?}", states(&snap)),
                }
            }
        }

        pub fn target(&self, name: &str) -> PathBuf {
            self.downloads.join(name)
        }
    }

    fn states(snap: &Snapshot) -> Vec<(String, ExtractState, Vec<LinkState>)> {
        snap.packages
            .iter()
            .map(|p| {
                let links = snap.links.iter().filter(|l| l.package_id == p.id).map(|l| l.state.clone()).collect();
                (p.name.clone(), p.extract_state.clone(), links)
            })
            .collect()
    }

    fn package<'a>(snap: &'a Snapshot, p: &PackageInfo) -> &'a PackageInfo {
        snap.packages.iter().find(|x| x.id == p.id).expect("package in snapshot")
    }

    fn state(snap: &Snapshot, p: &PackageInfo) -> ExtractState {
        package(snap, p).extract_state.clone()
    }

    fn ended(snap: &Snapshot, p: &PackageInfo) -> bool {
        matches!(state(snap, p), ExtractState::Done | ExtractState::Failed { .. })
    }

    fn pkgs(ps: &[&PackageInfo]) -> Selection {
        Selection { packages: ps.iter().map(|p| p.id).collect(), links: vec![] }
    }

    fn links(ls: &[&LinkInfo]) -> Selection {
        Selection { packages: vec![], links: ls.iter().map(|l| l.id).collect() }
    }

    /// Next event matching `f`, skipping others; fails after `WAIT`.
    async fn wait_for(rx: &mut Receiver<EngineEvent>, mut f: impl FnMut(&EngineEvent) -> bool) -> EngineEvent {
        tokio::time::timeout(WAIT, async {
            loop {
                match rx.recv().await {
                    Ok(e) if f(&e) => return e,
                    Ok(_) | Err(RecvError::Lagged(_)) => {}
                    Err(RecvError::Closed) => panic!("event stream closed"),
                }
            }
        })
        .await
        .expect("timed out waiting for an event")
    }

    async fn next_prompt(rx: &mut Receiver<EngineEvent>) -> UserPrompt {
        match wait_for(rx, |e| matches!(e, EngineEvent::Prompt(_))).await {
            EngineEvent::Prompt(p) => p,
            _ => unreachable!(),
        }
    }

    /// The extract states the event stream reported for `p`, in order, until `stop`.
    async fn extract_states_until(
        rx: &mut Receiver<EngineEvent>,
        p: &PackageInfo,
        stop: impl Fn(&ExtractState) -> bool,
    ) -> Vec<ExtractState> {
        let mut seen: Vec<ExtractState> = Vec::new();
        wait_for(rx, |e| {
            if let EngineEvent::PackagesUpserted(ps) = e {
                for x in ps.iter().filter(|x| x.id == p.id) {
                    if seen.last() != Some(&x.extract_state) {
                        seen.push(x.extract_state.clone());
                    }
                }
            }
            seen.last().is_some_and(&stop)
        })
        .await;
        seen
    }

    /// Waits for `Done` and checks the way there: idle while downloading, then only
    /// `Extracting`. Returns the states from the first `Extracting` on.
    async fn extracting_then_done(rx: &mut Receiver<EngineEvent>, p: &PackageInfo) -> Vec<ExtractState> {
        let seen = extract_states_until(rx, p, |s| *s == ExtractState::Done).await;
        let from: Vec<ExtractState> = seen.iter().skip_while(|s| **s == ExtractState::Idle).cloned().collect();
        assert!(matches!(from.first(), Some(ExtractState::Extracting { .. })), "{seen:?}");
        assert!(
            from[..from.len() - 1].iter().all(|s| matches!(s, ExtractState::Extracting { .. })),
            "{seen:?}"
        );
        from
    }

    fn warnings(events: &[EngineEvent]) -> Vec<String> {
        events
            .iter()
            .filter_map(|e| match e {
                EngineEvent::Notice(Notice::Warning { text }) => Some(text.clone()),
                _ => None,
            })
            .collect()
    }

    /// Every event already waiting in `rx`.
    fn drain(rx: &mut Receiver<EngineEvent>) -> Vec<EngineEvent> {
        let mut out = Vec::new();
        while let Ok(e) = rx.try_recv() {
            out.push(e);
        }
        out
    }

    fn no_temp_files(dir: &Path) {
        let left: Vec<String> =
            tree(dir).into_iter().map(|(n, _)| n).filter(|n| n.ends_with(EXTRACT_TEMP_SUFFIX)).collect();
        assert!(left.is_empty(), "temporary files left: {left:?}");
    }

    fn small() -> Vec<(String, Vec<u8>)> {
        vec![("inside/one.txt".into(), b"one".to_vec()), ("two.bin".into(), data(5000, 2))]
    }

    fn big() -> Vec<(String, Vec<u8>)> {
        vec![("first.txt".into(), b"first".to_vec()), ("huge.bin".into(), data(EXTRACT_BLOCK * 4, 6))]
    }

    fn damaged(mut bytes: Vec<u8>) -> Vec<u8> {
        let at = bytes.len() / 2;
        bytes[at..at + 64].iter_mut().for_each(|b| *b ^= 0x5a);
        bytes
    }

    // ------------------------------------------------------------ the brief's tests

    #[tokio::test]
    async fn package_extracts_when_all_links_finish() {
        let mut h = harness().await;
        let urls = vec![h.serve("a.zip", zip_bytes(&small(), None)), h.serve("readme.txt", b"read me".to_vec())];
        let (p, _) = h.add("pack", &urls, None, None).await;
        let mut rx = h.engine.subscribe();
        h.engine.start().await;
        let seen = extracting_then_done(&mut rx, &p).await;
        let percents: Vec<u8> = seen
            .iter()
            .filter_map(|s| match s {
                ExtractState::Extracting { percent } => Some(*percent),
                _ => None,
            })
            .collect();
        assert!(percents.windows(2).all(|w| w[0] < w[1]), "{percents:?}");
        assert_eq!(std::fs::read(h.target("inside/one.txt")).unwrap(), b"one");
        assert_eq!(std::fs::read(h.target("two.bin")).unwrap(), data(5000, 2));
        let snap = h.engine.snapshot().await;
        assert_eq!(package(&snap, &p).extracted, vec!["a.zip".to_string()]);
        // Kept: delete_archives is off by default.
        assert!(h.target("a.zip").exists());
        no_temp_files(&h.downloads);
    }

    #[tokio::test]
    async fn subfolder_per_archive_target() {
        let mut h = harness().await;
        h.settings(|s| s.extraction.target = ExtractTarget::SubfolderPerArchive).await;
        let urls = vec![
            h.serve("Movie.Pack.part1.rar", std::fs::read(fixture("unrar-crate-version.rar")).unwrap()),
            h.serve("b.7z", sevenz_bytes(&small(), None)),
        ];
        // An existing folder of that name is used, not a new unique one.
        std::fs::create_dir_all(h.target("b")).unwrap();
        let (p, _) = h.add("pack", &urls, None, None).await;
        h.engine.start().await;
        h.until("done", |s| ended(s, &p)).await;
        assert_eq!(state(&h.engine.snapshot().await, &p), ExtractState::Done);
        assert_eq!(std::fs::read(h.target("Movie.Pack/VERSION")).unwrap(), b"unrar-0.4.0");
        assert_eq!(std::fs::read(h.target("b/inside/one.txt")).unwrap(), b"one");
        assert!(!h.target("inside").exists() && !h.target("VERSION").exists());
    }

    /// Archives whose name without extensions is `..` or ends in a dot: each subfolder is
    /// the cleaned name inside the package folder, and nothing appears beside it.
    #[tokio::test]
    async fn subfolder_names_from_dotted_archive_names_stay_inside() {
        let mut h = harness().await;
        h.settings(|s| s.extraction.target = ExtractTarget::SubfolderPerArchive).await;
        let one = |n: &str| vec![(format!("{n}.txt"), n.as_bytes().to_vec())];
        let urls = vec![
            h.serve("...zip", zip_bytes(&one("z"), None)),
            h.serve("...7z.001", sevenz_bytes(&one("s"), None)),
            h.serve("...tar.gz", gz(&tar_bytes(&one("t")))),
            h.serve("x..zip", zip_bytes(&one("x"), None)),
        ];
        let (p, links) = h.add("pack", &urls, None, None).await;
        let names: Vec<String> = links.iter().map(|l| l.name.clone()).collect();
        assert_eq!(names, ["...zip", "...7z.001", "...tar.gz", "x..zip"], "the downloaded names keep their dots");
        let parent = h.downloads.parent().unwrap().to_path_buf();
        let before = names_in(&parent);
        h.engine.start().await;
        let snap = h.until("ended", |s| ended(s, &p)).await;
        assert_eq!(state(&snap, &p), ExtractState::Done);
        let added: Vec<String> = new_names(&parent, &before);
        assert!(added.iter().all(|n| n == "downloads"), "nothing beside the package folder: {added:?}");
        for (file, folder) in [("z.txt", "download"), ("s.txt", "download"), ("t.txt", "download"), ("x.txt", "x")] {
            assert!(h.target(folder).join(file).exists(), "{folder}/{file}");
        }
    }

    #[tokio::test]
    async fn delete_archives_after_success() {
        let mut h = harness().await;
        h.settings(|s| s.extraction.delete_archives = true).await;
        let parts = {
            let tmp = TempDir::new().unwrap();
            let paths = write_pieces(tmp.path(), "a.7z", &sevenz_bytes(&small(), None), 2);
            paths.iter().map(|p| std::fs::read(p).unwrap()).collect::<Vec<_>>()
        };
        let urls = vec![h.serve("a.7z.001", parts[0].clone()), h.serve("a.7z.002", parts[1].clone())];
        let (p, l) = h.add("pack", &urls, None, None).await;
        h.engine.start().await;
        h.until("done", |s| ended(s, &p)).await;
        let snap = h.engine.snapshot().await;
        assert_eq!(state(&snap, &p), ExtractState::Done);
        assert!(h.target("two.bin").exists());
        assert!(!h.target("a.7z.001").exists() && !h.target("a.7z.002").exists(), "every part is deleted");
        for link in &l {
            let now = snap.links.iter().find(|x| x.id == link.id).unwrap();
            assert_eq!(now.state, LinkState::Finished, "the links stay");
        }
    }

    #[tokio::test]
    async fn delete_archives_not_after_failure() {
        let mut h = harness().await;
        h.settings(|s| s.extraction.delete_archives = true).await;
        let urls = vec![h.serve("bad.zip", damaged(zip_bytes(&big(), None)))];
        let (p, _) = h.add("pack", &urls, None, None).await;
        h.engine.start().await;
        h.until("failed", |s| ended(s, &p)).await;
        assert!(matches!(state(&h.engine.snapshot().await, &p), ExtractState::Failed { .. }));
        assert!(h.target("bad.zip").exists());
        no_temp_files(&h.downloads);
    }

    #[tokio::test]
    async fn needs_password_prompts_and_continues() {
        let mut h = harness().await;
        let urls = vec![h.serve("s.zip", zip_bytes(&small(), Some("secret")))];
        let (p, _) = h.add("pack", &urls, None, None).await;
        let mut rx = h.engine.subscribe();
        h.engine.start().await;
        let UserPrompt { id, kind } = next_prompt(&mut rx).await;
        assert_eq!(kind, PromptKind::ArchivePassword { archive: "s.zip".into() });
        assert_eq!(state(&h.engine.snapshot().await, &p), ExtractState::NeedsPassword { prompt_id: id });
        h.engine.answer_prompt(id, PromptAnswer::Password("secret".into())).await;
        wait_for(&mut rx, |e| *e == EngineEvent::PromptClosed(id)).await;
        let snap = h.until("done", |s| ended(s, &p)).await;
        assert_eq!(state(&snap, &p), ExtractState::Done);
        assert_eq!(std::fs::read(h.target("inside/one.txt")).unwrap(), b"one");
        assert_eq!(snap.settings.extraction.passwords, vec!["secret".to_string()]);
        let changed = drain(&mut rx).into_iter().any(|e| {
            matches!(e, EngineEvent::SettingsChanged(s) if s.extraction.passwords == ["secret".to_string()])
        });
        assert!(changed, "the new password is announced with the settings");
    }

    /// A password the engine learned meanwhile is not lost by a save built before it.
    #[tokio::test]
    async fn a_learned_password_survives_an_older_save() {
        let mut h = harness().await;
        let urls = vec![h.serve("s.zip", zip_bytes(&small(), Some("secret")))];
        let (p, _) = h.add("pack", &urls, None, None).await;
        let mut rx = h.engine.subscribe();
        h.engine.start().await;
        let UserPrompt { id, .. } = next_prompt(&mut rx).await;
        let mut stale = h.engine.snapshot().await.settings;
        stale.extraction.overwrite = true;
        h.engine.answer_prompt(id, PromptAnswer::Password("secret".into())).await;
        let snap = h.until("done", |s| ended(s, &p)).await;
        assert_eq!(snap.settings.extraction.passwords, vec!["secret".to_string()]);
        assert!(snap.settings.revision > stale.revision, "learning a password is a change");

        assert!(h.engine.update_settings(stale).await.is_err(), "built before the password was learned");
        let mut rebased = h.engine.snapshot().await.settings;
        rebased.extraction.overwrite = true;
        h.engine.update_settings(rebased).await.unwrap();
        let s = h.engine.snapshot().await.settings;
        assert!(s.extraction.overwrite);
        assert_eq!(s.extraction.passwords, vec!["secret".to_string()]);
    }

    #[tokio::test]
    async fn package_password_is_tried_first() {
        let mut h = harness().await;
        h.settings(|s| s.extraction.passwords = vec!["saved-1".into(), "saved-2".into()]).await;
        let urls = vec![h.serve("s.zip", zip_bytes(&small(), Some("pkgpw")))];
        let (p, _) = h.add("pack", &urls, Some("pkgpw"), None).await;
        let mut rx = h.engine.subscribe();
        h.engine.start().await;
        h.until("done", |s| ended(s, &p)).await;
        let snap = h.engine.snapshot().await;
        assert_eq!(state(&snap, &p), ExtractState::Done);
        assert!(!drain(&mut rx).iter().any(|e| matches!(e, EngineEvent::Prompt(_))), "no question");
        // Only a password the user typed in answer to the question joins the saved list.
        assert_eq!(snap.settings.extraction.passwords, vec!["saved-1".to_string(), "saved-2".to_string()]);
    }

    #[tokio::test]
    async fn extraction_disabled_per_package_and_globally() {
        for global in [false, true] {
            let mut h = harness().await;
            h.settings(|s| s.extraction.enabled = global).await;
            let urls = vec![h.serve("a.zip", zip_bytes(&small(), None))];
            // Globally off: the package takes the global default; globally on: off for
            // this package only.
            let per_package = if global { Some(false) } else { Some(true) };
            let (p, _) = h.add("pack", &urls, None, per_package).await;
            let mut rx = h.engine.subscribe();
            h.engine.start().await;
            wait_for(&mut rx, |e| matches!(e, EngineEvent::Notice(Notice::PackageFinished { .. }))).await;
            // An extraction starts in the same step that announces the package.
            let snap = h.engine.snapshot().await;
            assert_eq!(state(&snap, &p), ExtractState::Idle, "global {global}");
            assert!(package(&snap, &p).extracted.is_empty());
            assert!(!h.target("two.bin").exists());
        }
    }

    // ------------------------------------------------------------ beyond the brief

    #[tokio::test]
    async fn a_repeated_package_finished_does_not_unpack_again() {
        let mut h = harness().await;
        let urls = vec![h.serve("a.zip", zip_bytes(&small(), None)), h.serve("b.txt", b"b".to_vec())];
        let (p, l) = h.add("pack", &urls, None, None).await;
        h.engine.start().await;
        h.until("done", |s| ended(s, &p)).await;
        std::fs::remove_file(h.target("two.bin")).unwrap();
        let mut rx = h.engine.subscribe();
        // A finished link disabled and enabled again: the package is announced again.
        h.engine.set_enabled(links(&[&l[0]]), false).await;
        h.engine.set_enabled(links(&[&l[0]]), true).await;
        wait_for(&mut rx, |e| matches!(e, EngineEvent::Notice(Notice::PackageFinished { .. }))).await;
        let snap = h.engine.snapshot().await;
        assert_eq!(state(&snap, &p), ExtractState::Done);
        assert!(!h.target("two.bin").exists(), "not unpacked again");
        let extracting = drain(&mut rx).iter().any(|e| {
            matches!(e, EngineEvent::PackagesUpserted(ps)
                if ps.iter().any(|x| x.id == p.id && matches!(x.extract_state, ExtractState::Extracting { .. })))
        });
        assert!(!extracting);
    }

    #[tokio::test]
    async fn extract_now_unpacks_again_and_works_with_auto_extract_off() {
        let mut h = harness().await;
        let urls = vec![h.serve("a.zip", zip_bytes(&small(), None))];
        let (p, l) = h.add("pack", &urls, None, Some(false)).await;
        let mut rx = h.engine.subscribe();
        h.engine.start().await;
        wait_for(&mut rx, |e| matches!(e, EngineEvent::Notice(Notice::PackageFinished { .. }))).await;
        assert_eq!(state(&h.engine.snapshot().await, &p), ExtractState::Idle);
        // Selected by its link.
        h.engine.extract_now(links(&[&l[0]])).await;
        h.until("done", |s| ended(s, &p)).await;
        assert_eq!(std::fs::read(h.target("inside/one.txt")).unwrap(), b"one");
        assert_eq!(package(&h.engine.snapshot().await, &p).extracted, vec!["a.zip".to_string()]);
        // Already listed: unpacked again all the same.
        std::fs::remove_file(h.target("inside/one.txt")).unwrap();
        let mut rx = h.engine.subscribe();
        h.engine.extract_now(pkgs(&[&p])).await;
        extract_states_until(&mut rx, &p, |s| *s == ExtractState::Done).await;
        assert_eq!(std::fs::read(h.target("inside/one.txt")).unwrap(), b"one");
    }

    #[tokio::test]
    async fn extract_now_does_nothing_without_a_complete_archive() {
        let mut h = harness().await;
        let urls = vec![h.serve("a.txt", b"a".to_vec()), h.serve("x.part2.rar", b"not the first part".to_vec())];
        let (p, _) = h.add("pack", &urls, None, Some(false)).await;
        h.engine.start().await;
        h.until("finished", |s| s.links.iter().all(|l| l.state == LinkState::Finished)).await;
        let mut rx = h.engine.subscribe();
        h.engine.extract_now(pkgs(&[&p])).await;
        // The command's own events are out when it returns.
        assert_eq!(state(&h.engine.snapshot().await, &p), ExtractState::Idle);
        assert!(!drain(&mut rx).iter().any(|e| matches!(e, EngineEvent::PackagesUpserted(_))));
    }

    #[tokio::test]
    async fn a_reset_part_is_forgotten_and_its_download_unpacks_again() {
        let mut h = harness().await;
        let urls = vec![h.serve("a.zip", zip_bytes(&small(), None))];
        let (p, l) = h.add("pack", &urls, None, None).await;
        h.engine.start().await;
        h.until("done", |s| ended(s, &p)).await;
        std::fs::remove_file(h.target("two.bin")).unwrap();
        h.engine.reset(links(&[&l[0]])).await;
        let snap = h.engine.snapshot().await;
        assert!(package(&snap, &p).extracted.is_empty());
        assert_eq!(state(&snap, &p), ExtractState::Idle);
        let mut rx = h.engine.subscribe();
        h.engine.start().await;
        extracting_then_done(&mut rx, &p).await;
        assert_eq!(std::fs::read(h.target("two.bin")).unwrap(), data(5000, 2));
        assert_eq!(package(&h.engine.snapshot().await, &p).extracted, vec!["a.zip".to_string()]);
    }

    /// Starts the package's extraction and holds it with part of `huge.bin` written.
    async fn held(h: &mut H, name: &str) -> (PackageInfo, Vec<LinkInfo>, fault::HoldGuard) {
        let hold = fault::hold_after_first_block(&h.target(name));
        let urls = vec![h.serve(name, zip_bytes(&big(), None))];
        let (p, l) = h.add(name, &urls, None, None).await;
        h.engine.start().await;
        reached(&hold).await;
        assert!(matches!(state(&h.engine.snapshot().await, &p), ExtractState::Extracting { .. }));
        let names: Vec<String> = names_in(&h.downloads);
        assert!(names.iter().any(|n| n.ends_with(EXTRACT_TEMP_SUFFIX)), "{names:?}");
        assert!(!h.target("huge.bin").exists());
        (p, l, hold)
    }

    #[tokio::test]
    async fn a_reset_mid_extraction_cancels_it_and_leaves_no_partial_file() {
        let mut h = harness().await;
        let (p, l, _hold) = held(&mut h, "c.zip").await;
        // Returns once the extraction has stopped and the reset is done.
        h.engine.reset(links(&[&l[0]])).await;
        let snap = h.engine.snapshot().await;
        assert_eq!(state(&snap, &p), ExtractState::Idle);
        assert!(!h.target("huge.bin").exists());
        no_temp_files(&h.downloads);
        assert!(!h.target("c.zip").exists(), "the reset deleted the archive");
        // Not complete any more, so not resumed: the engine is stopped (everything had
        // finished), the part waits to be downloaded again.
        assert_eq!(snap.links.iter().find(|x| x.id == l[0].id).unwrap().state, LinkState::Queued);
        // Once it has, the package unpacks again.
        let mut rx = h.engine.subscribe();
        h.engine.start().await;
        extracting_then_done(&mut rx, &p).await;
        assert_eq!(std::fs::read(h.target("huge.bin")).unwrap(), data(EXTRACT_BLOCK * 4, 6));
    }

    #[tokio::test]
    async fn remove_of_a_package_being_extracted_stops_it_and_completes() {
        let mut h = harness().await;
        let (p, _, _hold) = held(&mut h, "c.zip").await;
        h.engine.remove(pkgs(&[&p]), RemoveMode::WithFiles).await;
        let snap = h.engine.snapshot().await;
        assert!(snap.packages.iter().all(|x| x.id != p.id));
        assert!(!h.target("c.zip").exists());
        assert!(!h.target("huge.bin").exists());
        no_temp_files(&h.downloads);
    }

    #[tokio::test]
    async fn a_folder_change_mid_extraction_cancels_it_then_moves_the_files() {
        let mut h = harness().await;
        let (p, _, _hold) = held(&mut h, "c.zip").await;
        let elsewhere = h.data.path().join("elsewhere");
        let patch = PackagePatch {
            id: p.id,
            name: None,
            save_to: Some(elsewhere.display().to_string()),
            comment: None,
            archive_password: None,
            auto_extract: None,
        };
        h.engine.update_package(patch).await;
        assert!(elsewhere.join("c.zip").exists(), "moved once the extraction stopped");
        assert!(!h.target("c.zip").exists());
        assert!(!h.target("huge.bin").exists());
        no_temp_files(&h.downloads);
        // Then it picks up again, in the new folder.
        let snap = h.until("done", |s| ended(s, &p)).await;
        assert_eq!(state(&snap, &p), ExtractState::Done);
        assert_eq!(std::fs::read(elsewhere.join("huge.bin")).unwrap(), data(EXTRACT_BLOCK * 4, 6));
        assert_eq!(package(&snap, &p).extracted, vec!["c.zip".to_string()]);
        no_temp_files(&elsewhere);
    }

    fn move_to(p: &PackageInfo, folder: &Path) -> PackagePatch {
        PackagePatch {
            id: p.id,
            name: None,
            save_to: Some(folder.display().to_string()),
            comment: None,
            archive_password: None,
            auto_extract: None,
        }
    }

    #[tokio::test]
    async fn a_forced_run_that_gave_way_resumes_forced() {
        let mut h = harness().await;
        let urls = vec![h.serve("c.zip", zip_bytes(&big(), None))];
        let (p, _) = h.add("pack", &urls, None, Some(false)).await;
        let mut rx = h.engine.subscribe();
        h.engine.start().await;
        wait_for(&mut rx, |e| matches!(e, EngineEvent::Notice(Notice::PackageFinished { .. }))).await;
        let hold = fault::hold_after_first_block(&h.target("c.zip"));
        h.engine.extract_now(pkgs(&[&p])).await;
        reached(&hold).await;
        let elsewhere = h.data.path().join("elsewhere");
        h.engine.update_package(move_to(&p, &elsewhere)).await;
        // Auto-extract is off for this package: only the forced run's own resumption
        // can finish it.
        let snap = h.until("done", |s| ended(s, &p)).await;
        assert_eq!(state(&snap, &p), ExtractState::Done);
        assert!(elsewhere.join("huge.bin").exists());
    }

    #[tokio::test]
    async fn a_list_only_removal_of_an_unrelated_link_does_not_interrupt() {
        let mut h = harness().await;
        let hold = fault::hold_after_first_block(&h.target("c.zip"));
        let urls = vec![h.serve("c.zip", zip_bytes(&big(), None)), h.serve("note.txt", b"note".to_vec())];
        let (p, l) = h.add("pack", &urls, None, None).await;
        h.engine.start().await;
        reached(&hold).await;
        h.engine.remove(links(&[&l[1]]), RemoveMode::ListOnly).await;
        assert!(matches!(state(&h.engine.snapshot().await, &p), ExtractState::Extracting { .. }));
        drop(hold);
        let snap = h.until("done", |s| ended(s, &p)).await;
        assert_eq!(state(&snap, &p), ExtractState::Done);
        assert_eq!(std::fs::read(h.target("huge.bin")).unwrap(), data(EXTRACT_BLOCK * 4, 6));
    }

    #[tokio::test]
    async fn a_package_asking_for_a_password_that_gives_way_asks_again_afterwards() {
        let mut h = harness().await;
        let urls = vec![h.serve("s.zip", zip_bytes(&small(), Some("secret")))];
        let (p, _) = h.add("pack", &urls, None, None).await;
        let mut rx = h.engine.subscribe();
        h.engine.start().await;
        let first = next_prompt(&mut rx).await;
        let elsewhere = h.data.path().join("elsewhere");
        h.engine.update_package(move_to(&p, &elsewhere)).await;
        wait_for(&mut rx, |e| *e == EngineEvent::PromptClosed(first.id)).await;
        let second = next_prompt(&mut rx).await;
        assert!(second.id > first.id);
        h.engine.answer_prompt(second.id, PromptAnswer::Password("secret".into())).await;
        let snap = h.until("done", |s| ended(s, &p)).await;
        assert_eq!(state(&snap, &p), ExtractState::Done);
        assert_eq!(std::fs::read(elsewhere.join("inside/one.txt")).unwrap(), b"one");
    }

    #[tokio::test]
    async fn other_commands_are_not_held_up_by_a_running_extraction() {
        let mut h = harness().await;
        let (p, _, hold) = held(&mut h, "c.zip").await;
        // Commands about the package that do not touch its files, and other work.
        h.engine.set_priority(pkgs(&[&p]), Priority::Higher).await;
        let other = vec![h.serve("other.bin", data(1000, 1))];
        let (_, o) = h.add("other", &other, None, Some(false)).await;
        h.engine.start().await;
        h.until("the other download", |s| s.links.iter().any(|l| l.id == o[0].id && l.state == LinkState::Finished))
            .await;
        assert!(matches!(state(&h.engine.snapshot().await, &p), ExtractState::Extracting { .. }));
        drop(hold);
        h.until("done", |s| ended(s, &p)).await;
        assert_eq!(std::fs::read(h.target("huge.bin")).unwrap(), data(EXTRACT_BLOCK * 4, 6));
    }

    #[tokio::test]
    async fn shutdown_during_extraction_returns_and_the_package_is_idle_at_the_next_open() {
        let mut h = harness().await;
        let (p, _, _hold) = held(&mut h, "c.zip").await;
        tokio::time::timeout(WAIT, h.engine.shutdown()).await.expect("shutdown returns");
        assert!(!h.target("huge.bin").exists());
        no_temp_files(&h.downloads);
        let engine = Engine::open(config(&h.data.path().join("engine"), &h.downloads)).await.unwrap();
        let snap = engine.snapshot().await;
        assert_eq!(state(&snap, &p), ExtractState::Idle);
        assert!(package(&snap, &p).extracted.is_empty());
        engine.shutdown().await;
    }

    #[tokio::test]
    async fn a_wrong_password_answer_asks_again() {
        let mut h = harness().await;
        let urls = vec![h.serve("s.zip", zip_bytes(&small(), Some("secret")))];
        let (p, _) = h.add("pack", &urls, None, None).await;
        let mut rx = h.engine.subscribe();
        h.engine.start().await;
        let first = next_prompt(&mut rx).await;
        h.engine.answer_prompt(first.id, PromptAnswer::Password("nope".into())).await;
        wait_for(&mut rx, |e| *e == EngineEvent::PromptClosed(first.id)).await;
        let second = next_prompt(&mut rx).await;
        assert!(second.id > first.id);
        assert_eq!(second.kind, PromptKind::ArchivePassword { archive: "s.zip".into() });
        assert_eq!(state(&h.engine.snapshot().await, &p), ExtractState::NeedsPassword { prompt_id: second.id });
        h.engine.answer_prompt(second.id, PromptAnswer::Password("secret".into())).await;
        let snap = h.until("done", |s| ended(s, &p)).await;
        assert_eq!(state(&snap, &p), ExtractState::Done);
        // The wrong one is not remembered.
        assert_eq!(snap.settings.extraction.passwords, vec!["secret".to_string()]);
    }

    #[tokio::test]
    async fn cancel_on_the_password_prompt_fails_that_archive_only() {
        let mut h = harness().await;
        let urls = vec![
            h.serve("locked.zip", zip_bytes(&small(), Some("secret"))),
            h.serve("open.7z", sevenz_bytes(&big(), None)),
        ];
        let (p, _) = h.add("pack", &urls, None, None).await;
        let mut rx = h.engine.subscribe();
        h.engine.start().await;
        let prompt = next_prompt(&mut rx).await;
        assert_eq!(h.engine.snapshot().await.prompts, vec![prompt.clone()], "the open password question");
        h.engine.answer_prompt(prompt.id, PromptAnswer::Cancel).await;
        let snap = h.until("ended", |s| ended(s, &p)).await;
        assert!(snap.prompts.is_empty(), "{:?}", snap.prompts);
        let ExtractState::Failed { reason } = state(&snap, &p) else { panic!("{:?}", state(&snap, &p)) };
        assert!(reason.contains("locked.zip") && reason.to_lowercase().contains("password"), "{reason}");
        assert_eq!(std::fs::read(h.target("huge.bin")).unwrap(), data(EXTRACT_BLOCK * 4, 6));
        assert!(!h.target("two.bin").exists());
        assert_eq!(package(&snap, &p).extracted, vec!["open.7z".to_string()]);
        let warned = warnings(&drain(&mut rx));
        assert!(warned.iter().any(|w| w.contains("pack") && w.contains("locked.zip")), "{warned:?}");
    }

    #[tokio::test]
    async fn one_failing_archive_fails_the_package_and_the_other_files_stay() {
        let mut h = harness().await;
        let urls = vec![
            h.serve("bad.zip", damaged(zip_bytes(&big(), None))),
            h.serve("good.7z", sevenz_bytes(&small(), None)),
        ];
        let (p, _) = h.add("pack", &urls, None, None).await;
        let mut rx = h.engine.subscribe();
        h.engine.start().await;
        let snap = h.until("ended", |s| ended(s, &p)).await;
        let ExtractState::Failed { reason } = state(&snap, &p) else { panic!("{:?}", state(&snap, &p)) };
        assert!(reason.contains("bad.zip"), "{reason}");
        assert_eq!(std::fs::read(h.target("inside/one.txt")).unwrap(), b"one");
        assert_eq!(package(&snap, &p).extracted, vec!["good.7z".to_string()]);
        let warned = warnings(&drain(&mut rx));
        assert!(
            warned.iter().any(|w| w.contains("pack") && w.contains("bad.zip") && w.contains("damaged")),
            "{warned:?}"
        );
        no_temp_files(&h.downloads);
    }

    #[tokio::test]
    async fn delete_archives_is_skipped_when_entries_were_unsafe() {
        let mut h = harness().await;
        h.settings(|s| s.extraction.delete_archives = true).await;
        let urls = vec![h.serve("slip.zip", zip_bytes(&with_escapes(), None))];
        let (p, _) = h.add("pack", &urls, None, None).await;
        let mut rx = h.engine.subscribe();
        h.engine.start().await;
        let snap = h.until("ended", |s| ended(s, &p)).await;
        // Unsafe entries do not fail the extraction.
        assert_eq!(state(&snap, &p), ExtractState::Done);
        assert!(h.target("slip.zip").exists(), "kept: something in it was refused");
        assert_eq!(std::fs::read(h.target("ok.txt")).unwrap(), b"fine");
        let warned = warnings(&drain(&mut rx));
        let about: Vec<&String> = warned.iter().filter(|w| w.contains("slip.zip")).collect();
        assert_eq!(about.len(), 1, "one warning: {warned:?}");
        assert!(about[0].contains(&ESCAPES.len().to_string()), "{warned:?}");
        assert!(about[0].contains("../evil.txt"), "{warned:?}");
    }

    #[tokio::test]
    async fn removing_a_package_closes_its_password_question() {
        let mut h = harness().await;
        let urls = vec![h.serve("s.zip", zip_bytes(&small(), Some("secret")))];
        let (p, _) = h.add("pack", &urls, None, None).await;
        let mut rx = h.engine.subscribe();
        h.engine.start().await;
        let prompt = next_prompt(&mut rx).await;
        h.engine.remove(pkgs(&[&p]), RemoveMode::ListOnly).await;
        assert!(drain(&mut rx).contains(&EngineEvent::PromptClosed(prompt.id)));
        // A late answer changes nothing.
        h.engine.answer_prompt(prompt.id, PromptAnswer::Password("secret".into())).await;
        assert!(!h.target("two.bin").exists());
        assert!(h.engine.snapshot().await.settings.extraction.passwords.is_empty());
    }

    #[tokio::test]
    async fn nothing_is_unpacked_at_open() {
        let mut h = harness().await;
        let urls = vec![h.serve("a.zip", zip_bytes(&small(), None))];
        let (p, _) = h.add("pack", &urls, None, None).await;
        h.engine.start().await;
        h.until("done", |s| ended(s, &p)).await;
        std::fs::remove_file(h.target("two.bin")).unwrap();
        h.engine.shutdown().await;
        let engine = Engine::open(config(&h.data.path().join("engine"), &h.downloads)).await.unwrap();
        // An extraction would show in the first snapshot: it is started in the same
        // step that queues it.
        let snap = engine.snapshot().await;
        assert_eq!(state(&snap, &p), ExtractState::Done);
        assert_eq!(package(&snap, &p).extracted, vec!["a.zip".to_string()]);
        assert!(!h.target("two.bin").exists());
        engine.shutdown().await;
    }

    /// The record of an unpacked archive follows its link into another package (split,
    /// merge, move): the announcement there does not unpack it again, and after a reopen
    /// the name is with the package that holds the link.
    #[tokio::test]
    async fn the_unpacked_record_travels_with_the_archive() {
        for how in ["split", "merge", "move"] {
            let mut h = harness().await;
            // Added first, so a merge goes into it.
            let other = vec![h.serve("other.txt", b"other".to_vec())];
            let (o, _) = h.add("other", &other, None, None).await;
            let urls = vec![h.serve("a.zip", zip_bytes(&small(), None)), h.serve("b.txt", b"b".to_vec())];
            let (p, l) = h.add("pack", &urls, None, None).await;
            h.engine.start().await;
            h.until("done", |s| ended(s, &p)).await;
            std::fs::remove_file(h.target("two.bin")).unwrap();
            let mut rx = h.engine.subscribe();
            let destination = match how {
                "split" => {
                    h.engine.split_to_new_package(vec![l[0].id], "split off".into()).await;
                    "split off"
                }
                "merge" => {
                    h.engine.merge_packages(pkgs(&[&p, &o]), "merged".into()).await;
                    "merged"
                }
                _ => {
                    let to = MoveTarget::IntoPackage { package: o.id, index: 0 };
                    h.engine.move_items(links(&[&l[0]]), to).await;
                    "other"
                }
            };
            wait_for(&mut rx, |e| {
                matches!(e, EngineEvent::Notice(Notice::PackageFinished { name }) if name == destination)
            })
            .await;
            let check = |snap: &Snapshot| {
                let holder = snap.links.iter().find(|x| x.id == l[0].id).unwrap().package_id;
                for q in &snap.packages {
                    let want: Vec<String> = if q.id == holder { vec!["a.zip".into()] } else { vec![] };
                    assert_eq!(q.extracted, want, "{how}: {}", q.name);
                    assert!(!matches!(q.extract_state, ExtractState::Extracting { .. }), "{how}: {}", q.name);
                }
            };
            check(&h.engine.snapshot().await);
            assert!(!h.target("two.bin").exists(), "{how}: not unpacked again");
            h.engine.shutdown().await;
            let engine = Engine::open(config(&h.data.path().join("engine"), &h.downloads)).await.unwrap();
            check(&engine.snapshot().await);
            engine.shutdown().await;
        }
    }

    /// The package being unpacked disappears into another package in the same folder
    /// (merged, or all its links moved) while its archive is unpacking: no file moves, so
    /// nothing gives way; the archive is recorded where its link is when it finishes, and
    /// that package's own announcement does not unpack it again. With `delete_archives`
    /// on, a second unpack would find the volumes gone and fail.
    #[tokio::test]
    async fn an_archive_finishing_after_its_package_was_merged_away_is_recorded_once() {
        for how in ["merge", "move"] {
            let mut h = harness().await;
            h.settings(|s| s.extraction.delete_archives = true).await;
            let hold = fault::hold_after_first_block(&h.target("c.zip"));
            // Added first: a merge goes into it.
            let a_urls = vec![h.serve("a.zip", zip_bytes(&small(), None))];
            let (a, _) = h.add("keeper", &a_urls, None, None).await;
            let b_urls = vec![h.serve("c.zip", zip_bytes(&big(), None))];
            let (b, bl) = h.add("merged away", &b_urls, None, None).await;
            h.engine.start().await;
            reached(&hold).await;
            match how {
                "merge" => h.engine.merge_packages(pkgs(&[&a, &b]), "keeper".into()).await,
                _ => {
                    let to = MoveTarget::IntoPackage { package: a.id, index: 0 };
                    h.engine.move_items(links(&bl.iter().collect::<Vec<_>>()), to).await
                }
            }
            assert!(h.engine.snapshot().await.packages.iter().all(|p| p.id != b.id), "{how}");
            drop(hold);
            let snap = h.until("c.zip recorded and keeper ended", |s| {
                package(s, &a).extracted.contains(&"c.zip".to_string()) && ended(s, &a)
                    && s.packages.iter().all(|p| !matches!(p.extract_state, ExtractState::Extracting { .. }))
            })
            .await;
            assert_eq!(state(&snap, &a), ExtractState::Done, "{how}");
            let mut names = package(&snap, &a).extracted.clone();
            names.sort();
            assert_eq!(names, ["a.zip", "c.zip"], "{how}");
            assert_eq!(std::fs::read(h.target("huge.bin")).unwrap(), data(EXTRACT_BLOCK * 4, 6), "{how}");
            assert!(!h.target("c.zip").exists(), "{how}: deleted after the one successful unpack");
            h.engine.shutdown().await;
            let engine = Engine::open(config(&h.data.path().join("engine"), &h.downloads)).await.unwrap();
            let mut names = package(&engine.snapshot().await, &a).extracted.clone();
            names.sort();
            assert_eq!(names, ["a.zip", "c.zip"], "{how}: after a reopen");
            engine.shutdown().await;
        }
    }

    /// A split that pulls a link out of a package in another folder moves its file: the
    /// package's extraction gives way first and resumes afterwards.
    #[tokio::test]
    async fn a_split_that_moves_files_gives_way_and_the_extraction_resumes() {
        let mut h = harness().await;
        let home_urls = vec![h.serve("home.txt", b"home".to_vec())];
        let (_, home) = h.add("home", &home_urls, None, Some(false)).await;
        let urls = vec![h.serve("c.zip", zip_bytes(&big(), None)), h.serve("note.txt", b"note".to_vec())];
        let (p, l) = h.add("pack", &urls, None, None).await;
        let elsewhere = h.data.path().join("elsewhere");
        // Nothing downloaded yet: only the folder changes.
        h.engine.update_package(move_to(&p, &elsewhere)).await;
        let hold = fault::hold_after_first_block(&elsewhere.join("c.zip"));
        h.engine.start().await;
        reached(&hold).await;
        let mut rx = h.engine.subscribe();
        // Into the home link's folder: note.txt moves from `elsewhere` to downloads.
        h.engine.split_to_new_package(vec![home[0].id, l[1].id], "split".into()).await;
        assert!(h.target("note.txt").exists() && !elsewhere.join("note.txt").exists());
        drop(hold);
        let seen = extract_states_until(&mut rx, &p, |s| *s == ExtractState::Done).await;
        assert!(seen.contains(&ExtractState::Idle), "stopped for the move, then resumed: {seen:?}");
        assert_eq!(std::fs::read(elsewhere.join("huge.bin")).unwrap(), data(EXTRACT_BLOCK * 4, 6));
        no_temp_files(&elsewhere);
    }

    /// An archive whose name gives no usable folder (here `CONIN$.zip`, which no file can
    /// be called on Windows, so the package is stored as if it had been downloaded) fails
    /// with a reason when every archive gets its own folder, and nothing is made.
    #[tokio::test]
    async fn an_archive_name_without_a_usable_folder_fails_and_writes_nothing() {
        use ferrofetch_core::storage::{ChangeSet, Store};
        use ferrofetch_shared::{Availability, LinkId, PackageId};
        let data = TempDir::new().unwrap();
        let downloads = data.path().join("downloads");
        let dir = data.path().join("engine");
        let link = LinkInfo {
            id: LinkId(1),
            package_id: PackageId(1),
            url: "http://127.0.0.1:9/CONIN$.zip".into(),
            name: "CONIN$.zip".into(),
            host: "127.0.0.1".into(),
            size: Some(100),
            state: LinkState::Finished,
            availability: Availability::Online,
            enabled: true,
            priority: Priority::Default,
            resumable: None,
            checksum: None,
            bytes_loaded: 100,
            speed_bps: 0,
            eta_secs: None,
            connections: 0,
            added_at: 0,
            finished_at: Some(0),
            comment: String::new(),
            pending_intake: None,
            scan_progress: None,
        };
        let p = PackageInfo {
            id: PackageId(1),
            list: ListKind::Downloads,
            name: "reserved".into(),
            save_to: downloads.display().to_string(),
            comment: String::new(),
            priority: Priority::Default,
            archive_password: None,
            auto_extract: true,
            extract_state: ExtractState::Idle,
            links: vec![LinkId(1)],
            added_at: 0,
            finish_announced: true,
            extracted: Vec::new(),
        };
        {
            let store = Store::open(&dir).unwrap();
            let changes = ChangeSet { upsert_packages: vec![(p.clone(), 0)], upsert_links: vec![link], ..ChangeSet::default() };
            store.save_batch(&changes).unwrap();
        }
        let engine = Engine::open(config(&dir, &downloads)).await.unwrap();
        let mut s = engine.snapshot().await.settings;
        s.extraction.target = ExtractTarget::SubfolderPerArchive;
        engine.update_settings(s).await.unwrap();
        let mut rx = engine.subscribe();
        engine.extract_now(pkgs(&[&p])).await;
        let snap = engine.snapshot().await;
        let ExtractState::Failed { reason } = state(&snap, &p) else { panic!("{:?}", state(&snap, &p)) };
        assert!(reason.contains("CONIN$.zip") && reason.contains("folder"), "{reason}");
        let warned = warnings(&drain(&mut rx));
        assert!(warned.iter().any(|w| w.contains("reserved") && w.contains("CONIN$.zip")), "{warned:?}");
        assert!(names_in(&downloads).is_empty(), "nothing made: {:?}", names_in(&downloads));
        engine.shutdown().await;
    }

    #[tokio::test]
    async fn packages_are_unpacked_one_at_a_time() {
        let mut h = harness().await;
        let (first, _, hold) = held(&mut h, "c.zip").await;
        let urls = vec![h.serve("d.7z", sevenz_bytes(&small(), None))];
        let (second, _) = h.add("second", &urls, None, None).await;
        h.engine.start().await;
        h.until("second downloaded", |s| {
            s.links.iter().filter(|l| l.package_id == second.id).all(|l| l.state == LinkState::Finished)
        })
        .await;
        // Waits behind the first.
        assert_eq!(state(&h.engine.snapshot().await, &second), ExtractState::Idle);
        drop(hold);
        h.until("both done", |s| ended(s, &first) && ended(s, &second)).await;
        assert!(h.target("inside/one.txt").exists());
        assert!(h.target("huge.bin").exists());
    }
}
