use super::*;

/// A full object id the raw rows use.
const OLD: &str = "1111111111111111111111111111111111111111";
/// A second full object id the raw rows use.
const NEW: &str = "2222222222222222222222222222222222222222";
/// The object id git prints for a side that does not exist.
const ZERO: &str = "0000000000000000000000000000000000000000";

/// The six files row 1 reads: a two-hunk change whose body holds lines that look like
/// headers, an empty-file add, a mode-only change, a rename, a binary change and a deleted
/// file with a quoted name and no newline at its end.
const SIX_FILES: &str = "\
diff --git a/src/main.rs b/src/main.rs
index 1111111..2222222 100644
--- a/src/main.rs
+++ b/src/main.rs
@@ -1,3 +1,3 @@
 fn main() {
-    old();
+    new();
 }
@@ -10,2 +10,3 @@ fn tail
--- x
+++ x
+ok
 diff --git a/q b/q
diff --git a/empty.txt b/empty.txt
new file mode 100644
index 0000000..e69de29
diff --git a/run.sh b/run.sh
old mode 100644
new mode 100755
diff --git a/old name.txt b/new name.txt
similarity index 90%
rename from old name.txt
rename to new name.txt
index 3333333..4444444 100644
--- a/old name.txt
+++ b/new name.txt
@@ -1 +1 @@
-a
+b
diff --git a/img.png b/img.png
index 5555555..6666666 100644
Binary files a/img.png and b/img.png differ
diff --git \"a/tab\\there\" \"b/tab\\there\"
deleted file mode 100644
index 7777777..0000000
--- \"a/tab\\there\"
+++ /dev/null
@@ -1 +0,0 @@
-last
\\ No newline at end of file
";

/// The kinds and texts of a hunk's lines. Input: the hunk. Output: the pairs.
fn shown<'a>(hunk: &Hunk<'a>) -> Vec<(LineKind, &'a [u8])> {
    hunk.lines
        .iter()
        .map(|line| (line.kind, line.text))
        .collect()
}

/// A patch of one file with `hunks` hunks of `lines` context lines of `width` bytes each.
/// Inputs: the path, the hunk count, the lines per hunk and the line width. Output: the
/// patch text.
fn file(path: &str, hunks: usize, lines: usize, width: usize) -> String {
    let mut text = format!("diff --git a/{path} b/{path}\nindex 1111111..2222222 100644\n");
    text.push_str(&format!("--- a/{path}\n+++ b/{path}\n"));
    for hunk in 0..hunks {
        let start = hunk * (lines + 10) + 1;
        text.push_str(&format!("@@ -{start},{lines} +{start},{lines} @@\n"));
        for _ in 0..lines {
            text.push(' ');
            text.push_str(&"x".repeat(width));
            text.push('\n');
        }
    }
    text
}

/// The bytes of body text a page shows. Inputs: the patch and the page. Output: the bytes.
fn page_bytes(patch: &Patch<'_>, page: &Page) -> usize {
    page_lines(patch, page)
        .iter()
        .map(|line| line.text.len())
        .sum()
}

/// Whether a page keeps both bounds: at most [`PAGE_LINES_MAX`] lines and at most
/// [`PAGE_BUDGET`] bytes of them. Inputs: the patch and the page. Output: the answer.
fn within(patch: &Patch<'_>, page: &Page) -> bool {
    page_lines(patch, page).len() <= PAGE_LINES_MAX && page_bytes(patch, page) <= PAGE_BUDGET
}

/// A patch reads into its files with their paths, status, modes and kind, and each hunk
/// into its ranges and lines, read by the hunk's counts so body lines that look like
/// headers stay body lines, with quoted names unquoted.
#[test]
fn a_patch_reads_into_files_and_hunks_with_their_ranges() {
    let patch = patch(SIX_FILES.as_bytes(), false).unwrap();
    assert!(!patch.overflow);
    assert_eq!(patch.files.len(), 6);
    let [changed, empty, mode, renamed, binary, deleted] = &patch.files[..] else {
        unreachable!();
    };
    assert_eq!(changed.old_path.as_deref(), Some(&b"src/main.rs"[..]));
    assert_eq!(changed.new_path.as_deref(), Some(&b"src/main.rs"[..]));
    assert_eq!(changed.status, FileStatus::Modified);
    assert_eq!(changed.hunks.len(), 2);
    assert_eq!(
        (changed.hunks[0].old, changed.hunks[0].new),
        ((1, 3), (1, 3))
    );
    assert_eq!(
        shown(&changed.hunks[0]),
        vec![
            (LineKind::Context, &b"fn main() {"[..]),
            (LineKind::Remove, &b"    old();"[..]),
            (LineKind::Add, &b"    new();"[..]),
            (LineKind::Context, &b"}"[..]),
        ]
    );
    assert_eq!(
        (changed.hunks[1].old, changed.hunks[1].new),
        ((10, 2), (10, 3))
    );
    assert_eq!(
        shown(&changed.hunks[1]),
        vec![
            (LineKind::Remove, &b"-- x"[..]),
            (LineKind::Add, &b"++ x"[..]),
            (LineKind::Add, &b"ok"[..]),
            (LineKind::Context, &b"diff --git a/q b/q"[..]),
        ]
    );
    assert_eq!(empty.status, FileStatus::Added);
    assert_eq!(empty.old_path, None);
    assert_eq!(empty.new_path.as_deref(), Some(&b"empty.txt"[..]));
    assert_eq!(empty.new_mode, Some(0o100644));
    assert!(empty.hunks.is_empty());
    assert_eq!(mode.status, FileStatus::Modified);
    assert_eq!(mode.new_path.as_deref(), Some(&b"run.sh"[..]));
    assert_eq!(
        (mode.old_mode, mode.new_mode),
        (Some(0o100644), Some(0o100755))
    );
    assert!(mode.hunks.is_empty());
    assert_eq!(renamed.status, FileStatus::Renamed);
    assert_eq!(renamed.similarity, Some(90));
    assert_eq!(renamed.old_path.as_deref(), Some(&b"old name.txt"[..]));
    assert_eq!(renamed.new_path.as_deref(), Some(&b"new name.txt"[..]));
    assert_eq!(
        (renamed.hunks[0].old, renamed.hunks[0].new),
        ((1, 1), (1, 1))
    );
    assert!(binary.binary);
    assert_eq!(binary.new_path.as_deref(), Some(&b"img.png"[..]));
    assert!(binary.hunks.is_empty());
    assert_eq!(deleted.status, FileStatus::Deleted);
    assert_eq!(deleted.old_path.as_deref(), Some(&b"tab\there"[..]));
    assert_eq!(deleted.new_path, None);
    assert_eq!(
        (deleted.hunks[0].old, deleted.hunks[0].new),
        ((1, 1), (0, 0))
    );
    assert_eq!(
        shown(&deleted.hunks[0]),
        vec![
            (LineKind::Remove, &b"last"[..]),
            (LineKind::NoNewline, &b" No newline at end of file"[..]),
        ]
    );
    for file in &patch.files {
        for hunk in &file.hunks {
            assert!(hunk.lines.iter().all(|line| !line.clipped));
        }
    }
}

/// Pages hold whole hunks of one file each, filled while the next hunk fits both bounds,
/// with the header on a file's first page and `next` naming the page after, the same on
/// every call.
#[test]
fn a_page_holds_whole_hunks_within_the_budget_and_names_the_next() {
    let text = format!(
        "{}{}",
        file("big.rs", 10, 40, 100),
        file("small.rs", 1, 3, 10)
    );
    let patch = patch(text.as_bytes(), false).unwrap();
    let pages = pages(&patch);
    assert_eq!(pages, super::pages(&patch));
    assert!(pages.len() >= 3);
    for (at, page) in pages.iter().enumerate() {
        assert_eq!(page.index as usize, at);
        let last = at + 1 == pages.len();
        assert_eq!(page.next, (!last).then(|| page.index + 1));
        assert!(page.part.is_none());
        assert!(!page.hunks.is_empty());
        assert!(within(&patch, page));
        let first_of_file = at == 0 || pages[at - 1].file != page.file;
        assert_eq!(page.header, first_of_file);
        if first_of_file {
            assert_eq!(page.hunks.start, 0);
        } else {
            let before = &pages[at - 1];
            assert_eq!(page.hunks.start, before.hunks.end);
            let hunk = &patch.files[page.file as usize].hunks[page.hunks.start as usize];
            let added: usize = hunk.lines.iter().map(|line| line.text.len()).sum();
            assert!(
                page_bytes(&patch, before) + added > PAGE_BUDGET
                    || page_lines(&patch, before).len() + hunk.lines.len() > PAGE_LINES_MAX
            );
        }
        let ends_file = last || pages[at + 1].file != page.file;
        if ends_file {
            assert_eq!(
                page.hunks.end as usize,
                patch.files[page.file as usize].hunks.len()
            );
        }
    }
    assert_eq!(pages.last().unwrap().file, 1);
    let lone = super::patch(
        b"diff --git a/run.sh b/run.sh\nold mode 100644\nnew mode 100755\n",
        false,
    )
    .unwrap();
    let only = super::pages(&lone);
    assert_eq!(only.len(), 1);
    assert!(only[0].header && only[0].hunks.is_empty() && only[0].part.is_none());
    assert_eq!(only[0].next, None);
}

/// A hunk over the byte budget or the line bound is cut between lines into parts numbered
/// from one, each within both and together covering every line once; a line longer than
/// the budget reads clipped to it, so no page ever passes either bound.
#[test]
fn a_hunk_over_the_budget_is_cut_at_line_boundaries_into_numbered_parts() {
    let text = file("wide.rs", 1, 600, 100);
    let patch = patch(text.as_bytes(), false).unwrap();
    let pages = pages(&patch);
    let parts: Vec<&Part> = pages.iter().filter_map(|page| page.part.as_ref()).collect();
    assert_eq!(parts.len(), pages.len());
    assert!(parts.len() >= 3);
    let mut covered = 0;
    for (at, (page, part)) in pages.iter().zip(&parts).enumerate() {
        assert!(page.hunks.is_empty());
        assert_eq!(part.hunk, 0);
        assert_eq!(part.number as usize, at + 1);
        assert_eq!(part.of as usize, parts.len());
        assert_eq!(part.lines.start, covered);
        assert!(part.lines.end > part.lines.start);
        covered = part.lines.end;
        assert!(within(&patch, page));
        assert_eq!(page.header, at == 0);
    }
    assert_eq!(covered, 600);
    let long = "y".repeat(30 * 1024);
    let clipped = format!(
        "diff --git a/min.js b/min.js\n--- a/min.js\n+++ b/min.js\n@@ -1 +1 @@\n-a\n+{long}\n"
    );
    let read = super::patch(clipped.as_bytes(), false).unwrap();
    let lines = &read.files[0].hunks[0].lines;
    assert_eq!(lines[1].kind, LineKind::Add);
    assert!(lines[1].clipped);
    assert_eq!(lines[1].text.len(), LINE_BYTES_MAX);
    assert_eq!(LINE_BYTES_MAX, PAGE_BUDGET);
    assert!(!lines[0].clipped);
    for page in super::pages(&read) {
        assert!(within(&read, &page));
    }
    let empty = format!(
        "diff --git a/blank.txt b/blank.txt\n--- a/blank.txt\n+++ b/blank.txt\n@@ -0,0 +1,1200 @@\n{}",
        "+\n".repeat(1200)
    );
    let read = super::patch(empty.as_bytes(), false).unwrap();
    let blank = super::pages(&read);
    assert_eq!(blank.len(), 3);
    let sizes: Vec<u32> = blank
        .iter()
        .map(|page| {
            let part = page.part.as_ref().unwrap();
            assert_eq!(page_bytes(&read, page), 0);
            part.lines.end - part.lines.start
        })
        .collect();
    assert_eq!(sizes, vec![512, 512, 176]);
    assert_eq!(PAGE_LINES_MAX, 512);
    let big = format!("{}{}", file("a.rs", 3, 300, 90), file("b.rs", 4, 50, 200));
    let read = super::patch(big.as_bytes(), false).unwrap();
    for page in super::pages(&read) {
        assert!(within(&read, &page), "{page:?}");
    }
}

/// A patch cut at the read bound keeps every whole file and the complete hunks of the
/// cut file, drops a file whose header was cut, reads nothing past the bound and says it
/// overflowed; a raw or numstat list over its bound is refused whole.
#[test]
fn input_past_the_byte_bound_reads_as_overflow_without_reading_further() {
    let whole = format!("{}{}", file("one.rs", 2, 3, 10), file("two.rs", 3, 3, 10));
    let third = whole.rfind("@@ -27,3").unwrap();
    let cut = &whole.as_bytes()[..third + 20];
    let read = super::patch(cut, true).unwrap();
    assert!(read.overflow);
    assert_eq!(read.files.len(), 2);
    assert_eq!(read.files[0].hunks.len(), 2);
    assert_eq!(read.files[1].hunks.len(), 2);
    let header = whole.find("diff --git a/two.rs").unwrap();
    let in_header = &whole.as_bytes()[..header + 30];
    let read = super::patch(in_header, true).unwrap();
    assert!(read.overflow);
    assert_eq!(read.files.len(), 1);
    assert_eq!(read.files[0].hunks.len(), 2);
    let mut large = String::new();
    let mut n = 0;
    while large.len() <= DIFF_BYTES_MAX + 64 * 1024 {
        large.push_str(&file(&format!("f{n}.rs"), 1, 8, 100));
        n += 1;
    }
    let bytes = large.as_bytes();
    let read = super::patch(bytes, false).unwrap();
    assert!(read.overflow);
    assert!(read.files.len() < n);
    let end = bytes.as_ptr() as usize + DIFF_BYTES_MAX;
    for file in &read.files {
        for hunk in &file.hunks {
            for line in &hunk.lines {
                assert!(line.text.as_ptr() as usize + line.text.len() <= end);
            }
        }
    }
    let record = format!(":100644 100644 {OLD} {NEW} M\0p\0");
    assert_eq!(
        raw(record.repeat(FILES_MAX + 1).as_bytes()).unwrap_err(),
        TOO_LARGE
    );
    assert_eq!(
        raw(record.repeat(FILES_MAX).as_bytes()).unwrap().len(),
        FILES_MAX
    );
    let wide = format!(":100644 100644 {OLD} {NEW} M\0{}\0", "p".repeat(4000));
    let over = wide.repeat(LISTING_BYTES_MAX / wide.len() + 1);
    assert!(over.len() > LISTING_BYTES_MAX);
    assert_eq!(raw(over.as_bytes()).unwrap_err(), TOO_LARGE);
    let count = "1\t1\tp\0";
    assert_eq!(
        numstat(count.repeat(FILES_MAX + 1).as_bytes()).unwrap_err(),
        TOO_LARGE
    );
    let long = format!("1\t1\t{}\0", "p".repeat(4000));
    let over = long.repeat(LISTING_BYTES_MAX / long.len() + 1);
    assert_eq!(numstat(over.as_bytes()).unwrap_err(), TOO_LARGE);
}

/// Raw records read each change's modes, object ids, status and paths, a rename or copy
/// with its score and both sides apart, past blank fields between records.
#[test]
fn raw_records_read_renames_and_copies_with_each_side_apart() {
    let text = format!(
        ":100644 100644 {OLD} {NEW} M\0src/a.rs\0\0\
         :000000 100644 {ZERO} {NEW} A\0new.rs\0\
         :100644 000000 {OLD} {ZERO} D\0gone.rs\0\
         :100644 100644 {OLD} {NEW} R087\0old.rs\0new name.rs\0\
         :100644 100644 {OLD} {OLD} C100\0src/a.rs\0copy.rs\0\
         :100644 120000 {OLD} {NEW} T\0link\0"
    );
    let read = raw(text.as_bytes()).unwrap();
    let seen: Vec<_> = read
        .iter()
        .map(|change| {
            (
                change.status,
                change.path,
                change.old_path,
                change.old_mode,
                change.new_mode,
                change.old_oid,
                change.new_oid,
            )
        })
        .collect();
    assert_eq!(
        seen,
        vec![
            (
                Status::Modified,
                &b"src/a.rs"[..],
                None,
                0o100644,
                0o100644,
                OLD,
                NEW
            ),
            (Status::Added, &b"new.rs"[..], None, 0, 0o100644, ZERO, NEW),
            (
                Status::Deleted,
                &b"gone.rs"[..],
                None,
                0o100644,
                0,
                OLD,
                ZERO
            ),
            (
                Status::Renamed(87),
                &b"new name.rs"[..],
                Some(&b"old.rs"[..]),
                0o100644,
                0o100644,
                OLD,
                NEW
            ),
            (
                Status::Copied(100),
                &b"copy.rs"[..],
                Some(&b"src/a.rs"[..]),
                0o100644,
                0o100644,
                OLD,
                OLD
            ),
            (
                Status::TypeChanged,
                &b"link"[..],
                None,
                0o100644,
                0o120000,
                OLD,
                NEW
            ),
        ]
    );
    assert_eq!(raw(b""), Ok(Vec::new()));
}

/// Numstat reads each path's added and removed lines, a binary file as no count, and a
/// rename's empty path field followed by both sides.
#[test]
fn numstat_reads_binary_as_no_lines() {
    let read = numstat(b"3\t1\tsrc/a.rs\0-\t-\timg.png\x005\t0\t\0old.rs\0new.rs\0").unwrap();
    assert_eq!(
        read,
        vec![
            LineCount {
                added: Some(3),
                removed: Some(1),
                path: &b"src/a.rs"[..],
                old_path: None,
            },
            LineCount {
                added: None,
                removed: None,
                path: &b"img.png"[..],
                old_path: None,
            },
            LineCount {
                added: Some(5),
                removed: Some(0),
                path: &b"new.rs"[..],
                old_path: Some(&b"old.rs"[..]),
            },
        ]
    );
    assert_eq!(numstat(b""), Ok(Vec::new()));
}

/// A hunk before any file, a bad hunk range, a body shorter than its counts, a body line
/// with an unknown mark, a bad escape in a quoted name and a cut patch read as whole are
/// refused, and so are raw and numstat records of the wrong shape.
#[test]
fn a_malformed_header_or_hunk_range_is_refused() {
    let head = "diff --git a/a b/a\n--- a/a\n+++ b/a\n";
    let refused = [
        "@@ -1 +1 @@\n-a\n+b\n".to_owned(),
        format!("{head}@@ -x +1 @@\n-a\n+b\n"),
        format!("{head}@@ -1 +1\n-a\n+b\n"),
        format!("{head}@@ -1,2 +1 @@\n-a\n+b\n"),
        format!("{head}@@ -1,2 +1 @@\n-a\n+b\ndiff --git a/b b/b\n"),
        format!("{head}@@ -1 +1 @@\n*a\n+b\n"),
        "diff --git \"a/x\\q\" \"b/x\\q\"\nold mode 100644\nnew mode 100755\n".to_owned(),
        "diff --git a/one b/two three\nold mode 100644\nnew mode 100755\n".to_owned(),
        format!("{head}@@ -1 +1 @@\n-a\n"),
    ];
    for text in &refused {
        assert_eq!(
            patch(text.as_bytes(), false).unwrap_err(),
            PATCH_INVALID,
            "{text:?}"
        );
    }
    let whole = format!("{}{}", file("one.rs", 2, 3, 10), file("two.rs", 3, 3, 10));
    let third = whole.rfind("@@ -27,3").unwrap();
    assert_eq!(
        patch(&whole.as_bytes()[..third + 20], false).unwrap_err(),
        PATCH_INVALID
    );
    for record in [
        format!(":10064x 100644 {OLD} {NEW} M\0p\0"),
        format!(":100644 100644 {} {NEW} M\0p\0", &OLD[..39]),
        format!(":100644 100644 {OLD} {NEW} M\0"),
        format!(":100644 100644 {OLD} {NEW} R087\0only.rs\0"),
        format!(":100644 100644 {OLD} {NEW} R101\0a\0b\0"),
        format!("100644 100644 {OLD} {NEW} M\0p\0"),
    ] {
        assert_eq!(
            raw(record.as_bytes()).unwrap_err(),
            RAW_INVALID,
            "{record:?}"
        );
    }
    for record in [
        &b"x\t1\tp\0"[..],
        &b"1\t2\0"[..],
        &b"99999999999\t1\tp\0"[..],
        &b"1\t1\t\0old\0"[..],
    ] {
        assert_eq!(numstat(record).unwrap_err(), NUMSTAT_INVALID, "{record:?}");
    }
}

#[test]
fn the_tab_git_ends_a_label_with_is_not_part_of_the_name() {
    let spaced = "\
diff --git a/a b b/a b
index 1111111..2222222 100644
--- a/a b\t
+++ b/a b\t
@@ -1 +1 @@
-old
+new
";
    let read = patch(spaced.as_bytes(), false).unwrap();
    assert_eq!(read.files.len(), 1);
    assert_eq!(read.files[0].old_path.as_deref(), Some(&b"a b"[..]));
    assert_eq!(read.files[0].new_path.as_deref(), Some(&b"a b"[..]));

    let quoted = "\
diff --git \"a/x\\ty\" \"b/x\\ty\"
index 1111111..2222222 100644
--- \"a/x\\ty\"\t
+++ \"b/x\\ty\"\t
@@ -1 +1 @@
-old
+new
";
    let read = patch(quoted.as_bytes(), false).unwrap();
    assert_eq!(read.files.len(), 1);
    assert_eq!(read.files[0].old_path.as_deref(), Some(&b"x\ty"[..]));
    assert_eq!(read.files[0].new_path.as_deref(), Some(&b"x\ty"[..]));
}
