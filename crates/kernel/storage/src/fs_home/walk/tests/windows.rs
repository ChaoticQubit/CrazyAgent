use super::super::super::copy::{ADD_STAGING, COPY_BOUNDS, CopyProgress};
use super::super::{BEFORE_CHECK_ENTRY, Copying, copy_into};
use super::{base, move_src, names, spot, tree};
use std::cell::{Cell, RefCell};
use std::fs;
use std::path::Path;

#[test]
fn a_named_stream_added_to_a_copied_file_before_its_check_is_refused_unverified() {
    let (_temp, base) = base();
    fs::create_dir(base.join("src")).unwrap();
    fs::write(base.join("src/f.txt"), "f\n").unwrap();
    let staged = base.clone();
    BEFORE_CHECK_ENTRY.with(|step| {
        *step.borrow_mut() = Some(Box::new(move || {
            let staging = names(&staged)
                .into_iter()
                .find(|name| name.starts_with(ADD_STAGING))
                .expect("the copy's staging folder is beside the source");
            fs::write(staged.join(staging).join("f.txt:extra"), "extra\n").unwrap();
        }));
    });
    assert_eq!(
        move_src(&base),
        Err("home_copy_unverified".to_owned()),
        "a named stream added to the copy is caught by its check"
    );
    assert_eq!(names(&base), ["src"], "nothing is left beside the source");
    assert_eq!(
        fs::read_to_string(base.join("src/f.txt")).unwrap(),
        "f\n",
        "the source is untouched"
    );
}

#[test]
fn a_file_encrypted_after_its_listing_is_refused_encrypted() {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_ENCRYPTED: u32 = 0x4000;
    let (_temp, base) = base();
    fs::create_dir(base.join("src")).unwrap();
    let file = base.join("src/e.txt");
    fs::write(&file, "e\n").unwrap();
    let encrypted = Cell::new(None);
    let skip = |inner: &Path, _: bool| {
        if inner == Path::new("e.txt") && encrypted.get().is_none() {
            let cipher = std::process::Command::new("cipher")
                .arg("/e")
                .arg(file.to_str().unwrap().trim_start_matches(r"\\?\"))
                .output()
                .unwrap();
            encrypted.set(Some(cipher.status.success()));
        }
        false
    };
    let parent = tree(&base);
    let copied = copy_into(
        spot(&parent, "src"),
        spot(&parent, "dst"),
        ADD_STAGING,
        Copying::Exact,
        COPY_BOUNDS,
        &CopyProgress::default(),
        &skip,
        &RefCell::new(Vec::new()),
        &|_, _| Ok(()),
    )
    .map(drop)
    .map_err(|error| error.0);
    let attributes = fs::metadata(&file).unwrap().file_attributes();
    assert!(
        encrypted.get() == Some(true) && attributes & FILE_ATTRIBUTE_ENCRYPTED != 0,
        "the file is encrypted after its listing: cipher {:?}, attributes {attributes:#x}",
        encrypted.get()
    );
    assert_eq!(
        copied,
        Err("home_copy_encrypted".to_owned()),
        "a file encrypted after its listing is refused"
    );
    assert_eq!(names(&base), ["src"], "nothing is made beside the source");
    assert_eq!(
        fs::read_to_string(&file).unwrap(),
        "e\n",
        "the source is untouched"
    );
}
