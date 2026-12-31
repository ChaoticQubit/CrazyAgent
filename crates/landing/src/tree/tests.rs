use super::*;
use crate::check::{LISTING_INVALID, TOO_LARGE};
use crate::diff::FILES_MAX;
use crate::{
    COMMIT_INVALID, LISTING_BYTES_MAX, OPTION_SHAPED, PATH_BYTES_MAX, PATH_INVALID, Prefix, Verb,
    argv,
};
use std::collections::BTreeMap;
use std::path::PathBuf;

/// A full SHA-1 object id the rows use.
const OID: &str = "0123456789abcdef0123456789abcdef01234567";
/// The agents' folder of a project made under the projects home, as path parts.
const AGENTS: [&str; 2] = [".crazyagent", "worktrees"];
/// A file mode.
const FILE: &str = "100644";
/// An executable file mode.
const EXEC: &str = "100755";
/// A link mode.
const LINK: &str = "120000";

/// An absolute path on this system from a Unix-shaped one. Input: the Unix-shaped path.
/// Output: the native path.
fn at(unix: &str) -> PathBuf {
    assert!(unix.starts_with('/'));
    if cfg!(windows) {
        PathBuf::from(format!("C:{}", unix.replace('/', "\\")))
    } else {
        PathBuf::from(unix)
    }
}

/// The prefix the rows build every verb with.
fn prefix() -> Prefix {
    Prefix {
        repo: at("/w/repo"),
        none: if cfg!(windows) {
            "C:/Windows/System32/crazyagent-none".to_owned()
        } else {
            "/dev/null".to_owned()
        },
        hooks: Vec::new(),
    }
}

/// A verb's argv as text. Input: the verb. Output: the words, or the refusal code.
fn words(verb: &Verb) -> Result<Vec<String>, &'static str> {
    argv(&prefix(), verb).map(|built| {
        built
            .into_iter()
            .map(|word| word.into_string().unwrap())
            .collect()
    })
}

/// A distinct full object id for a number. Input: the number, at least 1. Output: the id.
fn oid(number: usize) -> String {
    assert!(number > 0);
    format!("{number:040x}")
}

/// A tree as git would list it, from its files with their modes, and listings set by hand
/// for folders a row needs larger than its files make.
struct Tree {
    files: Vec<(String, &'static str)>,
    set: BTreeMap<String, Vec<u8>>,
}

impl Tree {
    /// A tree of files. Input: each file's path and mode. Output: the tree.
    fn of(files: &[(&str, &'static str)]) -> Tree {
        Tree {
            files: files
                .iter()
                .map(|(path, mode)| ((*path).to_owned(), *mode))
                .collect(),
            set: BTreeMap::new(),
        }
    }

    /// The `ls-tree -z <tree>:<folder>` output for one folder, empty for a folder the tree
    /// does not hold. Input: the folder, empty for the root. Output: the listing.
    fn listing(&self, folder: &str) -> Vec<u8> {
        if let Some(set) = self.set.get(folder) {
            return set.clone();
        }
        let mut entries: BTreeMap<&str, (&str, &str)> = BTreeMap::new();
        for (path, mode) in &self.files {
            let rest = if folder.is_empty() {
                Some(path.as_str())
            } else {
                path.strip_prefix(&format!("{folder}/"))
            };
            let Some(rest) = rest else { continue };
            match rest.split_once('/') {
                Some((name, _)) => entries.insert(name, ("040000", "tree")),
                None => entries.insert(rest, (*mode, "blob")),
            };
        }
        let mut out = Vec::new();
        for (name, (mode, kind)) in entries {
            out.extend_from_slice(format!("{mode} {kind} {OID}\t{name}\0").as_bytes());
        }
        out
    }
}

/// Walks a layout over a tree as R13b would, listing each folder it names. Inputs: the
/// changed paths and the tree. Output: the folders listed in order, and the answer: Ok
/// when clear, else the refusal code.
fn walk(changed: &[&str], tree: &Tree) -> (Vec<String>, Result<(), &'static str>) {
    let paths: Vec<&[u8]> = changed.iter().map(|path| path.as_bytes()).collect();
    let mut layout = match Layout::new(&paths) {
        Ok(layout) => layout,
        Err(code) => return (Vec::new(), Err(code)),
    };
    let mut asked = Vec::new();
    for _ in 0..=LAYOUT_LISTINGS_MAX + 1 {
        let folder = match layout.next() {
            Next::List(folder) => folder.to_owned(),
            Next::Clear => return (asked, Ok(())),
            Next::Refused(code) => return (asked, Err(code)),
        };
        let listing = tree.listing(&folder);
        asked.push(folder.clone());
        if let Err(code) = layout.feed(&folder, &listing) {
            assert_eq!(layout.next(), Next::Refused(code));
            return (asked, Err(code));
        }
    }
    panic!("the walk did not end within the listing bound");
}

/// The answer of a layout walk. Inputs: the changed paths and the tree. Output: Ok when
/// clear, else the refusal code.
fn layout(changed: &[&str], tree: &Tree) -> Result<(), &'static str> {
    walk(changed, tree).1
}

/// The file set of one bare layout under a folder. Inputs: the folder and its files
/// relative to it. Output: the full paths with their modes.
fn under(folder: &str, files: &[(&str, &'static str)]) -> Vec<(String, &'static str)> {
    files
        .iter()
        .map(|(name, mode)| (format!("{folder}/{name}"), *mode))
        .collect()
}

/// Borrows owned paths. Input: the owned paths with modes. Output: the borrowed ones.
fn refs<'a>(files: &'a [(String, &'static str)]) -> Vec<(&'a str, &'static str)> {
    files
        .iter()
        .map(|(path, mode)| (path.as_str(), *mode))
        .collect()
}

/// The paths of owned files. Input: the files. Output: their paths.
fn paths<'a>(files: &'a [(String, &'static str)]) -> Vec<&'a str> {
    files.iter().map(|(path, _)| path.as_str()).collect()
}

/// The `ls-tree -r -z -l` output of a tree's links and one plain file. Input: each link's
/// path and target. Output: the listing.
fn tree_list(links: &[(&str, &[u8])]) -> Vec<u8> {
    let mut out = format!("{FILE} blob {} {:>7}\tREADME\0", oid(9999), 4).into_bytes();
    for (at, (path, target)) in links.iter().enumerate() {
        out.extend_from_slice(
            format!("{LINK} blob {} {:>7}\t{path}\0", oid(at + 1), target.len()).as_bytes(),
        );
    }
    out
}

/// The `cat-file --batch` output for the ids a batch input asks, in order. Inputs: the
/// tree's links and their targets. Output: the output.
fn batch_output(links: &[TreeLink<'_>], targets: &[(&str, &[u8])]) -> Vec<u8> {
    let mut out = Vec::new();
    for (link, (_, target)) in links.iter().zip(targets) {
        if link.size <= PATH_BYTES_MAX {
            out.extend_from_slice(format!("{} blob {}\n", link.oid, target.len()).as_bytes());
            out.extend_from_slice(target);
            out.push(b'\n');
        }
    }
    out
}

/// Checks a tree's links as R13b would, from git's outputs. Inputs: every link of the tree
/// with its target, the changed link paths and the agents' folder parts. Output: Ok, or
/// the refusal code.
fn linked(tree: &[(&str, &[u8])], changed: &[&[u8]], agents: &[&str]) -> Result<(), &'static str> {
    let listing = tree_list(tree);
    let links = tree_links(&listing).unwrap();
    assert_eq!(links.len(), tree.len());
    let batch = batch_output(&links, tree);
    let read = targets(&batch, &links).unwrap();
    links_inside(changed, &links, &read, agents)
}

/// [`linked`] for text targets and changed paths. Inputs: as [`linked`]. Output: as
/// [`linked`].
fn outcome(tree: &[(&str, &str)], changed: &[&str], agents: &[&str]) -> Result<(), &'static str> {
    let tree: Vec<(&str, &[u8])> = tree
        .iter()
        .map(|(path, target)| (*path, target.as_bytes()))
        .collect();
    let changed: Vec<&[u8]> = changed.iter().map(|path| path.as_bytes()).collect();
    linked(&tree, &changed, agents)
}

/// One link case: every link of the tree with its target, and the changed link paths.
type LinkCase<'a> = (&'a [(&'a str, &'a str)], &'a [&'a str]);

/// The paths of a tree's links. Input: the links. Output: the paths.
fn link_paths<'a>(tree: &[(&'a str, &str)]) -> Vec<&'a str> {
    tree.iter().map(|(path, _)| *path).collect()
}

#[test]
fn every_tree_verb_builds_its_exact_words_and_refuses_an_unsafe_folder() {
    let mut head = words(&Verb::Toplevel).unwrap();
    head.truncate(head.len() - 2);
    for (folder, spec) in [("", OID.to_owned()), ("a b/c", format!("{OID}:a b/c"))] {
        let built = words(&Verb::TreeFolder {
            tree: OID.to_owned(),
            folder: folder.to_owned(),
        })
        .unwrap();
        assert_eq!(&built[..head.len()], &head[..], "{folder:?}");
        assert_eq!(
            &built[head.len()..],
            &["ls-tree", "-z", "--end-of-options", spec.as_str()][..],
            "{folder:?}"
        );
    }
    let cases: [(&str, &str, &str); 9] = [
        (OID, "-x", OPTION_SHAPED),
        ("-c x=y", "a", OPTION_SHAPED),
        (OID, "../x", PATH_INVALID),
        (OID, "a/../b", PATH_INVALID),
        (OID, "a/./b", PATH_INVALID),
        (OID, "/abs", PATH_INVALID),
        (OID, "a\0b", PATH_INVALID),
        ("HEAD", "a", COMMIT_INVALID),
        ("0123456", "a", COMMIT_INVALID),
    ];
    for (tree, folder, code) in cases {
        let verb = Verb::TreeFolder {
            tree: tree.to_owned(),
            folder: folder.to_owned(),
        };
        assert_eq!(words(&verb), Err(code), "{tree:?} {folder:?}");
    }
    let upper = Verb::TreeFolder {
        tree: OID.to_uppercase(),
        folder: "a".to_owned(),
    };
    assert_eq!(words(&upper), Err(COMMIT_INVALID));
}

#[test]
fn the_layout_lists_only_the_folders_a_layout_name_puts_in_play() {
    let plain = [
        ("src/objects/model.rs", FILE),
        ("src/refs/link.rs", FILE),
        ("docs/HEAD", FILE),
        ("head/index.html", FILE),
        ("README", FILE),
    ];
    let tree = Tree::of(&plain);
    let changed: Vec<&str> = plain.iter().map(|(path, _)| *path).collect();
    let (asked, answer) = walk(&changed, &tree);
    assert_eq!(answer, Ok(()));
    assert_eq!(asked, ["", "docs", "src"]);

    let (asked, answer) = walk(&["README", "src/main.rs", "a/b/c.txt"], &tree);
    assert_eq!(answer, Ok(()));
    assert!(asked.is_empty());
    let (asked, answer) = walk(&[], &tree);
    assert_eq!(answer, Ok(()));
    assert!(asked.is_empty());

    let folder_head = Tree::of(&[
        ("x/HEAD/a", FILE),
        ("x/objects/b", FILE),
        ("x/refs/c", FILE),
    ]);
    assert_eq!(layout(&["x/HEAD/a", "x/objects/b"], &folder_head), Ok(()));
    let no_store = Tree::of(&[("x/HEAD", FILE), ("x/objects/b", FILE), ("x/config", FILE)]);
    assert_eq!(layout(&["x/HEAD"], &no_store), Ok(()));

    let changed: [&[u8]; 1] = [b"src/refs/link.rs"];
    let mut layout = Layout::new(&changed).unwrap();
    assert_eq!(layout.next(), Next::List(""));
    let root = tree.listing("");
    assert_eq!(layout.feed("src", &root), Err(LISTING_INVALID));
    assert_eq!(layout.next(), Next::Refused(LISTING_INVALID));
    assert_eq!(layout.feed("", &root), Err(LISTING_INVALID));

    let mut layout = Layout::new(&changed).unwrap();
    layout.feed("", &root).unwrap();
    assert_eq!(layout.next(), Next::List("src"));
    layout.feed("src", &tree.listing("src")).unwrap();
    assert_eq!(layout.next(), Next::Clear);
    assert_eq!(
        layout.feed("src", &tree.listing("src")),
        Err(LISTING_INVALID)
    );
    assert_eq!(layout.next(), Next::Refused(LISTING_INVALID));
}

#[test]
fn every_bare_layout_is_refused_in_every_spelling_the_volume_folds_together() {
    let head = [("HEAD", FILE), ("config", FILE)];
    let store = [("objects/info/packs", FILE), ("refs/heads/main", FILE)];
    let layouts: [(&str, Vec<(&str, &'static str)>); 4] = [
        ("notes", [&head[..], &store[..]].concat()),
        (
            "docs/Mixed",
            vec![("Head", FILE), ("OBJECTS/x", FILE), ("Refs/y", FILE)],
        ),
        ("linked", vec![("HEAD", FILE), ("commondir", FILE)]),
        (
            "tools",
            vec![("HEAD", FILE), ("objects", EXEC), ("refs", EXEC)],
        ),
    ];
    for (folder, files) in &layouts {
        let mut all = under(folder, files);
        all.push(("README".to_owned(), FILE));
        let tree = Tree::of(&refs(&all));
        assert_eq!(
            layout(&paths(&all[..all.len() - 1]), &tree),
            Err(BARE_REPOSITORY),
            "{folder}"
        );
    }
    let link_head = Tree::of(&[("l/HEAD", LINK), ("l/commondir", FILE)]);
    assert_eq!(layout(&["l/HEAD"], &link_head), Err(BARE_REPOSITORY));
    let root_layout = Tree::of(&[("HEAD", FILE), ("objects/a", FILE), ("refs/b", FILE)]);
    assert_eq!(layout(&["objects/a"], &root_layout), Err(BARE_REPOSITORY));

    for (first, second) in [("evil", "evil"), ("evil", "Evil")] {
        let halves = [under(first, &store), under(second, &head)];
        let all = [halves[0].clone(), halves[1].clone()].concat();
        let tree = Tree::of(&refs(&all));
        for half in &halves {
            assert_eq!(
                layout(&paths(half), &tree),
                Err(BARE_REPOSITORY),
                "{first} {second} {:?}",
                paths(half)
            );
        }
    }

    for (objects, refs_name) in [("objects", "ref\u{17f}"), ("object\u{17f}", "refs")] {
        let files = [
            ("notes/HEAD".to_owned(), FILE),
            (format!("notes/{objects}/info/packs"), FILE),
            (format!("notes/{refs_name}/heads/main"), FILE),
        ];
        let tree = Tree::of(&refs(&files));
        assert_eq!(
            layout(&paths(&files), &tree),
            Err(BARE_REPOSITORY),
            "{objects} {refs_name}"
        );
    }
    let dotless = Tree::of(&[("notes/HEAD", FILE), ("notes/commond\u{131}r", FILE)]);
    assert_eq!(
        layout(&["notes/HEAD", "notes/commond\u{131}r"], &dotless),
        Err(BARE_REPOSITORY)
    );

    for (head_name, objects, refs_name) in [
        ("HE\u{200c}AD", "objects", "refs"),
        ("HEAD", "ob\u{feff}jects", "refs"),
        ("HEAD", "objects", "re\u{200c}fs"),
        ("\u{feff}HEAD", "objects\u{200c}", "\u{feff}refs\u{feff}"),
    ] {
        let files = [
            (format!("notes/{head_name}"), FILE),
            (format!("notes/{objects}/info/packs"), FILE),
            (format!("notes/{refs_name}/heads/main"), FILE),
            ("notes/config".to_owned(), FILE),
        ];
        let tree = Tree::of(&refs(&files));
        assert_eq!(
            layout(&paths(&files), &tree),
            Err(BARE_REPOSITORY),
            "{head_name:?} {objects:?} {refs_name:?}"
        );
    }
    for (folder, other, head_name) in [
        ("evil", "e\u{200c}vil", "HEAD"),
        ("evil", "\u{feff}evil", "HEAD"),
        ("evil", "evil", "HE\u{feff}AD"),
        ("evil", "evil", "\u{200c}HEAD"),
    ] {
        let store_half = under(folder, &store);
        let head_half = under(other, &[(head_name, FILE), ("config", FILE)]);
        let all = [store_half.clone(), head_half.clone()].concat();
        let tree = Tree::of(&refs(&all));
        for half in [&store_half, &head_half] {
            assert_eq!(
                layout(&paths(half), &tree),
                Err(BARE_REPOSITORY),
                "{folder:?} {other:?} {head_name:?}"
            );
        }
    }
}

#[test]
fn the_layout_bounds_refuse_too_many_folders_spellings_listings_or_bytes() {
    let folders =
        |count: usize| -> Vec<String> { (0..count).map(|at| format!("f{at}/HEAD")).collect() };
    for (count, fits) in [(LAYOUT_FOLDERS_MAX, true), (LAYOUT_FOLDERS_MAX + 1, false)] {
        let names = folders(count);
        let changed: Vec<&[u8]> = names.iter().map(|path| path.as_bytes()).collect();
        assert_eq!(Layout::new(&changed).is_ok(), fits, "{count}");
        if !fits {
            assert_eq!(Layout::new(&changed).err(), Some(TOO_LARGE));
        }
    }

    let spelled = |count: usize| -> Vec<String> {
        (0..count)
            .map(|at| format!("x{}/a", "\u{200c}".repeat(at)))
            .collect()
    };
    for (count, answer) in [
        (LAYOUT_FOLDERS_MAX, Ok(())),
        (LAYOUT_FOLDERS_MAX + 1, Err(TOO_LARGE)),
    ] {
        let names = spelled(count);
        let files: Vec<(&str, &'static str)> =
            names.iter().map(|path| (path.as_str(), FILE)).collect();
        assert_eq!(layout(&["x/HEAD"], &Tree::of(&files)), answer, "{count}");
    }

    let mut wide = Vec::new();
    for folder in 0..17 {
        for spelling in 0..LAYOUT_FOLDERS_MAX {
            wide.push(format!("x{folder}{}/a", "\u{200c}".repeat(spelling)));
        }
    }
    let files: Vec<(&str, &'static str)> = wide.iter().map(|path| (path.as_str(), FILE)).collect();
    let tree = Tree::of(&files);
    let changed: Vec<String> = (0..17).map(|folder| format!("x{folder}/HEAD")).collect();
    let changed: Vec<&str> = changed.iter().map(String::as_str).collect();
    let (asked, answer) = walk(&changed, &tree);
    assert_eq!(answer, Err(TOO_LARGE));
    assert_eq!(asked.len(), LAYOUT_LISTINGS_MAX);

    let padding = |bytes: usize| -> Vec<u8> {
        let mut out = Vec::new();
        let mut at = 0;
        while out.len() < bytes {
            out.extend_from_slice(format!("{FILE} blob {OID}\tp{at:0>60}\0").as_bytes());
            at += 1;
        }
        out
    };
    let mut big = Tree::of(&[("x/HEAD", FILE)]);
    let mut root = big.listing("");
    root.extend_from_slice(&padding(LISTING_BYTES_MAX + 1 - root.len()));
    big.set.insert(String::new(), root);
    assert_eq!(layout(&["x/HEAD"], &big), Err(TOO_LARGE));

    let names: Vec<String> = (0..9).map(|at| format!("f{at}/HEAD")).collect();
    let mut summed = Tree::of(&refs(
        &names
            .iter()
            .map(|path| (path.clone(), FILE))
            .collect::<Vec<_>>(),
    ));
    let pad = padding(LISTING_BYTES_MAX - 1024);
    for at in 0..9 {
        summed.set.insert(format!("f{at}"), pad.clone());
    }
    let changed: Vec<&str> = names.iter().map(String::as_str).collect();
    let (asked, answer) = walk(&changed, &summed);
    assert_eq!(answer, Err(TOO_LARGE));
    assert_eq!(asked.len(), 10);

    let non_utf8: [&[u8]; 1] = [b"x/\xff/HEAD"];
    assert_eq!(Layout::new(&non_utf8).err(), Some(LISTING_INVALID));
    let invalid: [&[u8]; 10] = [
        b"100644 blob 0123456789abcdef0123456789abcdef01234567\t\xff\0",
        b"100644 blob 0123456789abcdef0123456789abcdef01234567 a\0",
        b"10064 blob 0123456789abcdef0123456789abcdef01234567\ta\0",
        b"100644 blobs 0123456789abcdef0123456789abcdef01234567\ta\0",
        b"100644 blob 0123456\ta\0",
        b"100644 blob 0123456789abcdef0123456789abcdef01234567\t\0",
        b"100644 blob 0123456789abcdef0123456789abcdef01234567\ta/b\0",
        b"100644 blob 0123456789abcdef0123456789abcdef01234567\ta",
        b"100644 blob 0123456789abcdef0123456789abcdef01234567\ta\0\0",
        b"\0",
    ];
    for listing in invalid {
        let changed: [&[u8]; 1] = [b"x/HEAD"];
        let mut layout = Layout::new(&changed).unwrap();
        assert_eq!(
            layout.feed("", listing),
            Err(LISTING_INVALID),
            "{listing:?}"
        );
        assert_eq!(layout.next(), Next::Refused(LISTING_INVALID));
    }
}

#[test]
fn the_tree_link_reader_reads_link_paths_ids_and_padded_sizes() {
    let one = oid(1);
    let two = oid(2);
    let listing = format!(
        "{LINK} blob {one}      12\tdocs/link\0{FILE} blob {two}     300\tREADME\0160000 commit {two}       -\tsub\0{EXEC} blob {two} 7\trun.sh\0{LINK} blob {two} 4096\tl2\0"
    );
    let links = tree_links(listing.as_bytes()).unwrap();
    assert_eq!(
        links,
        vec![
            TreeLink {
                path: "docs/link",
                oid: one.as_str(),
                size: 12,
            },
            TreeLink {
                path: "l2",
                oid: two.as_str(),
                size: 4096,
            },
        ]
    );
    assert!(tree_links(b"").unwrap().is_empty());
    let latin = [
        format!("{FILE} blob {one}       3\t").into_bytes(),
        b"caf\xe9\0".to_vec(),
    ]
    .concat();
    assert!(tree_links(&latin).unwrap().is_empty());

    let invalid = [
        [
            format!("{LINK} blob {one}       3\t").into_bytes(),
            b"caf\xe9\0".to_vec(),
        ]
        .concat(),
        format!("{LINK} blob {one}       -\tl\0").into_bytes(),
        format!("{LINK} blob {one} x\tl\0").into_bytes(),
        format!("{LINK} blob {one}\tl\0").into_bytes(),
        format!("{LINK} blob 0123456 3\tl\0").into_bytes(),
        format!("12000 blob {one} 3\tl\0").into_bytes(),
        format!("{LINK} tree {one} 3\tl\0").into_bytes(),
        format!("{LINK} blob {one} 3 l\0").into_bytes(),
        format!("{LINK} blob {one} 3\t\0").into_bytes(),
        format!("{LINK} blob {one} 3\tl").into_bytes(),
        format!("{LINK} blob {one} 3\tl\0\0").into_bytes(),
    ];
    for listing in invalid {
        assert_eq!(tree_links(&listing), Err(LISTING_INVALID), "{listing:?}");
    }

    let mut many = Vec::new();
    for at in 0..=FILES_MAX {
        many.extend_from_slice(format!("{LINK} blob {one} 1\t{at}\0").as_bytes());
    }
    assert!(many.len() <= TREE_BYTES_MAX);
    assert_eq!(tree_links(&many), Err(TOO_LARGE));
    let over = vec![b'a'; TREE_BYTES_MAX + 1];
    assert_eq!(tree_links(&over), Err(TOO_LARGE));
}

#[test]
fn the_target_reader_reads_each_asked_target_and_nothing_else() {
    let (one, two, three) = (oid(1), oid(2), oid(3));
    let links = vec![
        TreeLink {
            path: "a",
            oid: one.as_str(),
            size: 5,
        },
        TreeLink {
            path: "b",
            oid: two.as_str(),
            size: PATH_BYTES_MAX + 1,
        },
        TreeLink {
            path: "c",
            oid: three.as_str(),
            size: 3,
        },
    ];
    assert_eq!(
        batch_input(&links),
        format!("{one}\n{three}\n").into_bytes()
    );
    let good = format!("{one} blob 5\nhello\n{three} blob 3\n../\n");
    assert_eq!(
        targets(good.as_bytes(), &links).unwrap(),
        vec![Some(&b"hello"[..]), None, Some(&b"../"[..])]
    );
    let long = [TreeLink {
        path: "b",
        oid: two.as_str(),
        size: PATH_BYTES_MAX + 1,
    }];
    assert!(batch_input(&long).is_empty());
    assert_eq!(targets(b"", &long).unwrap(), vec![None]);
    let edge = [TreeLink {
        path: "e",
        oid: one.as_str(),
        size: PATH_BYTES_MAX,
    }];
    assert_eq!(batch_input(&edge), format!("{one}\n").into_bytes());

    let invalid = [
        format!("{two} blob 5\nhello\n{three} blob 3\n../\n"),
        format!("{one} blob 6\nhello\n{three} blob 3\n../\n"),
        format!("{one} tree 5\nhello\n{three} blob 3\n../\n"),
        format!("{one} missing\n{three} blob 3\n../\n"),
        format!("{one} blob 5\nhel"),
        format!("{one} blob 5\nhello{three} blob 3\n../\n"),
        format!("{one} blob 5\nhello\n{three} blob 3\n../"),
        format!("{one} blob 5\nhello\n{three} blob 3\n../\nmore"),
        format!("{one} blob 5\nhello\n"),
        format!("{}\nhello\n", "x".repeat(LINK_HEADER_BYTES_MAX + 1)),
        String::new(),
    ];
    for output in invalid {
        assert_eq!(
            targets(output.as_bytes(), &links),
            Err(LISTING_INVALID),
            "{output:?}"
        );
    }
}

#[test]
fn a_changed_link_out_of_the_tree_into_the_agents_folder_or_a_git_folder_is_refused() {
    for target in [
        "/private/tmp",
        "../../outside",
        "../docs/../../outside",
        "../.crazyagent/worktrees/agent-3/target/bare",
        "../.CrazyAgent/Worktrees/agent-3",
        "./../.crazyagent/worktrees",
        "../.git/worktrees/agent-3/x",
        "../.GIT/worktrees/agent-3/x",
        "../.git/objects/evil",
        "../.Git",
        "../..",
    ] {
        let tree = [("docs/link", target)];
        assert_eq!(
            outcome(&tree, &["docs/link"], &AGENTS),
            Err(LINK_OUTSIDE),
            "{target}"
        );
    }
    assert_eq!(
        outcome(&[("tmp-link", "/private/tmp")], &["tmp-link"], &AGENTS),
        Err(LINK_OUTSIDE)
    );
    let land = [
        ("docs/readme", "../README"),
        ("docs/here", "."),
        ("a/b/docs", "../../docs"),
        ("docs/context", "../.crazyagent/context"),
        ("docs/worktrees", "../worktrees"),
        ("ci", ".github"),
        ("ignore", ".gitignore"),
        ("docs/hooks", "../.githooks"),
        ("docs/up", ".."),
    ];
    assert_eq!(outcome(&land, &link_paths(&land), &AGENTS), Ok(()));

    let agents_inside = [("docs/n", "../.crazyagent/worktrees/agent-3")];
    assert_eq!(outcome(&agents_inside, &["docs/n"], &[]), Ok(()));
    assert_eq!(
        outcome(&agents_inside, &["docs/n"], &AGENTS),
        Err(LINK_OUTSIDE)
    );
    assert_eq!(
        outcome(&[("n", "a/\u{e9}")], &["n"], &[]),
        Err(LINK_OUTSIDE)
    );
    for agents in [
        &[""][..],
        &["a/b"],
        &[".."],
        &["."],
        &["\u{e9}"],
        &[".crazyagent", ""],
    ] {
        assert_eq!(
            outcome(&land, &link_paths(&land), agents),
            Err(PATH_INVALID),
            "{agents:?}"
        );
    }
}

#[test]
fn a_changed_link_through_another_link_dots_or_a_folded_name_is_refused() {
    let refused: [&[(&str, &str)]; 6] = [
        &[
            ("p", ".crazyagent"),
            ("q", "p/worktrees/agent-3/target/bare"),
        ],
        &[("x/d", ".."), ("y", "x/d/../..")],
        &[(
            "t",
            ".crazyagent/worktrees/agent-3/lnk/../../../../target/bare",
        )],
        &[("k", ".crazyagent/wor\u{212A}trees/agent-3/target/bare")],
        &[
            ("\u{212A}", ".crazyagent"),
            ("o", "k/worktrees/agent-3/target/bare"),
        ],
        &[
            ("\u{17F}", ".crazyagent"),
            ("o2", "s/worktrees/agent-3/target/bare"),
        ],
    ];
    for tree in refused {
        assert_eq!(
            outcome(tree, &link_paths(tree), &AGENTS),
            Err(LINK_OUTSIDE),
            "{tree:?}"
        );
    }
    let plain = [("docs/readme", "../README"), ("a/b/docs", "../../docs")];
    assert_eq!(outcome(&plain, &link_paths(&plain), &AGENTS), Ok(()));
    let through_folder = [("d", "docs"), ("e", "d/readme")];
    assert_eq!(outcome(&through_folder, &["e"], &AGENTS), Err(LINK_OUTSIDE));
    let under_link = [("d", "docs"), ("d/x", "y")];
    assert_eq!(outcome(&under_link, &["d/x"], &AGENTS), Err(LINK_OUTSIDE));
    let case_blind = [("P", ".crazyagent"), ("q", "p/x")];
    assert_eq!(outcome(&case_blind, &["q"], &AGENTS), Err(LINK_OUTSIDE));

    let chain = [
        ("p", ".crazyagent"),
        ("q", "p/worktrees/agent-3/target/bare"),
    ];
    for half in [&["q"][..], &["p"]] {
        assert_eq!(
            outcome(&chain, half, &AGENTS),
            Err(LINK_OUTSIDE),
            "{half:?}"
        );
    }
    let kelvin = [
        ("\u{212A}", ".crazyagent"),
        ("o", "k/worktrees/agent-3/target/bare"),
    ];
    assert_eq!(outcome(&kelvin, &["o"], &AGENTS), Err(LINK_OUTSIDE));
}

#[test]
fn another_tree_link_through_a_changed_link_is_refused_and_a_non_ascii_link_folds_only_where_the_volume_can()
 {
    let through = "k/worktrees/agent-3/target/bare";
    let refused: [LinkCase<'_>; 7] = [
        (
            &[("o", through), ("\u{212A}", ".crazyagent")],
            &["\u{212A}"],
        ),
        (&[("\u{212A}", ".crazyagent"), ("o", through)], &["o"]),
        (
            &[
                ("o", "\u{212A}/worktrees/agent-3/target/bare"),
                ("k", ".crazyagent"),
            ],
            &["k"],
        ),
        (
            &[
                ("\u{DF}", ".crazyagent"),
                ("o", "ss/worktrees/agent-3/target/bare"),
            ],
            &["o"],
        ),
        (
            &[
                ("\u{FB03}", ".crazyagent"),
                ("o", "FFI/worktrees/agent-3/target/bare"),
            ],
            &["o"],
        ),
        (
            &[
                ("o", "\u{1E9E}/worktrees/agent-3/target/bare"),
                ("ss", ".crazyagent"),
            ],
            &["ss"],
        ),
        (
            &[
                ("o", "a\u{37E}/worktrees/agent-3/target/bare"),
                ("a;", ".crazyagent"),
            ],
            &["a;"],
        ),
    ];
    for (tree, changed) in refused {
        assert_eq!(
            outcome(tree, changed, &AGENTS),
            Err(LINK_OUTSIDE),
            "{tree:?} {changed:?}"
        );
    }
    let land: [LinkCase<'_>; 4] = [
        (
            &[("caf\u{E9}", "README"), ("docs/n", "../README")],
            &["docs/n"],
        ),
        (
            &[("caf\u{E9}", "README"), ("docs/n", "../cafe")],
            &["docs/n"],
        ),
        (&[("o", "caf\u{E9}/x"), ("n", "README")], &["n"]),
        (&[("o", "n/../README"), ("m", "README")], &["m"]),
    ];
    for (tree, changed) in land {
        assert_eq!(
            outcome(tree, changed, &AGENTS),
            Ok(()),
            "{tree:?} {changed:?}"
        );
    }
    let unread: [&str; 3] = ["/private/tmp", "a\0b", "../../x"];
    let mut wrong: Vec<String> = Vec::new();
    for target in unread {
        let tree = [("o", target), ("n", "README")];
        if outcome(&tree, &["n"], &AGENTS) != Err(LINK_OUTSIDE) {
            wrong.push(format!("{target:?}"));
        }
        assert_eq!(outcome(&tree, &[], &AGENTS), Ok(()), "{target:?}");
    }
    let non_utf8: [(&str, &[u8]); 2] = [("o", b"\xff/x"), ("n", b"README")];
    let changed: [&[u8]; 1] = [b"n"];
    if linked(&non_utf8, &changed, &AGENTS) != Err(LINK_OUTSIDE) {
        wrong.push("b\"\\xff/x\"".to_owned());
    }
    assert_eq!(linked(&non_utf8, &[], &AGENTS), Ok(()));
    assert_eq!(wrong, Vec::<String>::new());
    let owner_ends_at = [("o", "n"), ("n", "README")];
    assert_eq!(outcome(&owner_ends_at, &["n"], &AGENTS), Err(LINK_OUTSIDE));
}

#[test]
fn a_changed_link_with_a_non_ascii_path_a_long_or_non_utf8_target_or_absent_from_the_tree_is_refused()
 {
    assert_eq!(
        outcome(&[("caf\u{e9}", "README")], &["caf\u{e9}"], &AGENTS),
        Err(LINK_OUTSIDE)
    );
    let tree: [(&str, &[u8]); 1] = [("n", b"README")];
    let non_utf8_path: [&[u8]; 1] = [b"\xff"];
    assert_eq!(linked(&tree, &non_utf8_path, &AGENTS), Err(LINK_OUTSIDE));
    let bad_target: [(&str, &[u8]); 1] = [("n", b"a\xff")];
    let changed: [&[u8]; 1] = [b"n"];
    assert_eq!(linked(&bad_target, &changed, &AGENTS), Err(LINK_OUTSIDE));
    let nul: Vec<&str> = [".git\0x", "a\0b"]
        .into_iter()
        .filter(|target| outcome(&[("n", *target)], &["n"], &AGENTS) != Err(LINK_OUTSIDE))
        .collect();
    assert_eq!(nul, Vec::<&str>::new());
    assert_eq!(outcome(&[("n", "")], &["n"], &AGENTS), Err(LINK_OUTSIDE));

    let at_bound = "a".repeat(PATH_BYTES_MAX);
    assert_eq!(
        outcome(&[("n", at_bound.as_str())], &["n"], &AGENTS),
        Ok(())
    );
    let over = "a".repeat(PATH_BYTES_MAX + 1);
    assert_eq!(
        outcome(&[("n", over.as_str())], &["n"], &AGENTS),
        Err(LINK_OUTSIDE)
    );
    assert_eq!(
        outcome(&[("o", over.as_str()), ("n", "README")], &["n"], &AGENTS),
        Ok(())
    );

    assert_eq!(
        outcome(&[("n", "README")], &["m"], &AGENTS),
        Err(LISTING_INVALID)
    );
    assert_eq!(outcome(&[("n", "README")], &["N"], &AGENTS), Ok(()));
    let listing = tree_list(&[("n", b"README"), ("m", b"README")]);
    let links = tree_links(&listing).unwrap();
    let one: [Option<&[u8]>; 1] = [Some(b"README")];
    let changed: [&[u8]; 1] = [b"n"];
    assert_eq!(
        links_inside(&changed, &links, &one, &AGENTS),
        Err(LISTING_INVALID)
    );
}

#[test]
fn only_links_to_other_repositories_are_read_from_a_listing() {
    let listing = format!(
        "040000 tree {OID}\tdeep\0160000 commit {OID}\tdeep/in\tner\nx\0160000 commit {OID}\tz\0"
    );
    let wanted = [(&b"deep/in\tner\nx"[..], OID), (&b"z"[..], OID)];
    assert_eq!(links(listing.as_bytes()).expect("links"), wanted);
    assert_eq!(links(b"").expect("none"), []);
    for broken in [
        format!("160000 commit {OID}\tz"),
        format!("160000 commit {OID}\0"),
        "160000 commit 12\tz\0".to_owned(),
    ] {
        assert_eq!(links(broken.as_bytes()), Err(LISTING_INVALID), "{broken:?}");
    }
}
