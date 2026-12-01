use super::*;

const LIMIT: usize = 64 << 10;

/// Writes the bytes to a file named `name` in the folder. Inputs: the folder, the name and
/// the bytes. Output: the file's path.
fn written(folder: &Path, name: &str, bytes: &[u8]) -> PathBuf {
    let path = folder.join(name);
    std::fs::write(&path, bytes).unwrap();
    assert_eq!(std::fs::metadata(&path).unwrap().len(), bytes.len() as u64);
    path
}

/// A UTF-16LE task file: the byte order mark, then each of `units` as two bytes. Input: the
/// units. Output: the bytes.
fn utf16_task(units: usize) -> Vec<u8> {
    let mut bytes = vec![0xff, 0xfe];
    bytes.extend(std::iter::repeat_n([b'a', 0], units).flatten());
    assert_eq!(bytes.len(), 2 + units * 2);
    bytes
}

/// A text of exactly the limit reads whole, and one byte more reads none, both through
/// the plain read and through the definition read of a launchd or systemd file.
#[test]
fn a_text_of_the_limit_reads_whole_and_one_byte_more_reads_none() {
    let folder = tempfile::tempdir().unwrap();
    let at = written(folder.path(), "at", &vec![b'a'; LIMIT]);
    let past = written(folder.path(), "past", &vec![b'a'; LIMIT + 1]);
    assert_eq!(bounded_text(&at).map(|text| text.len()), Some(LIMIT));
    assert_eq!(bounded_text(&past), None);
    for platform in [Platform::MacOs, Platform::Linux] {
        assert_eq!(
            bounded_definition(&at, platform).map(|text| text.len()),
            Some(LIMIT)
        );
        assert_eq!(bounded_definition(&past, platform), None);
    }
}

/// A missing file, a folder and a file that is not UTF-8 each read none, and an empty file
/// reads as empty text.
#[test]
fn a_missing_file_a_folder_or_bytes_not_utf8_read_none() {
    let folder = tempfile::tempdir().unwrap();
    let missing = folder.path().join("missing");
    let latin = written(folder.path(), "latin", &[b'a', 0xe9, b'b']);
    let empty = written(folder.path(), "empty", &[]);
    for path in [&missing, &latin, &folder.path().to_path_buf()] {
        assert_eq!(bounded_text(path), None, "{}", path.display());
        assert_eq!(bounded_definition(path, Platform::MacOs), None);
    }
    assert_eq!(bounded_text(&empty).as_deref(), Some(""));
}

/// A Windows task of exactly the limit after its byte order mark reads whole; one unit more,
/// an odd byte, no byte order mark or a lone surrogate reads none.
#[test]
fn a_windows_task_of_the_limit_reads_whole_and_any_other_shape_reads_none() {
    let folder = tempfile::tempdir().unwrap();
    let units = (LIMIT - 2) / 2;
    let at = written(folder.path(), "at", &utf16_task(units));
    let past = written(folder.path(), "past", &utf16_task(units + 1));
    let mut odd_bytes = utf16_task(4);
    odd_bytes.push(b'a');
    let odd = written(folder.path(), "odd", &odd_bytes);
    let bare = written(folder.path(), "bare", &utf16_task(4)[2..]);
    let mut surrogate_bytes = utf16_task(1);
    surrogate_bytes.extend([0x00, 0xd8]);
    let surrogate = written(folder.path(), "surrogate", &surrogate_bytes);
    assert_eq!(
        bounded_definition(&at, Platform::Windows).map(|text| text.len()),
        Some(units)
    );
    for path in [&past, &odd, &bare, &surrogate] {
        assert_eq!(
            bounded_definition(path, Platform::Windows),
            None,
            "{}",
            path.display()
        );
    }
}
