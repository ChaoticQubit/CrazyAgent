use super::*;

/// A project with two files and an ignore line, with or without a repository of its own.
fn project(repository: bool) -> Case {
    let case = match repository {
        true => Case::repository(),
        false => Case::new(),
    };
    case.write("app.txt", "one\n");
    case.write("notes.txt", "mine\n");
    case.write(".gitignore", "*.log\nnotes.txt\n");
    case.write("debug.log", "noise\n");
    case.write("Cargo.toml", "[package]\n");
    case
}

#[test]
fn a_look_names_the_branch_and_every_file_with_its_contents() {
    for repository in [true, false] {
        let case = project(repository);
        let looked = case.look(false);
        assert_eq!(looked.repository, repository);
        assert_eq!(looked.file_count, Some(3));
        let digest = looked.digest.expect("a digest");
        case.write("notes.txt", "left out\n");
        assert_eq!(case.look(false).digest.as_ref(), Some(&digest));
        case.write("app.txt", "two\n");
        let changed = case.look(false).digest.expect("a digest");
        assert_ne!(changed, digest);
        case.write("late.txt", "late\n");
        assert_ne!(case.look(false).digest, Some(changed));
        case.write("app.txt", "one\n");
        fs::remove_file(case.project.join("late.txt")).expect("gone");
        assert_eq!(case.look(false).digest.as_ref(), Some(&digest));
        if repository {
            case.git(&["symbolic-ref", "HEAD", "refs/heads/other"]);
            assert_ne!(case.look(false).digest, Some(digest));
        }
    }
}

#[test]
fn a_look_leaves_out_what_only_the_repository_itself_ignores() {
    let case = project(true);
    case.write(".git/info/exclude", "app.txt\n");
    let looked = case.look(false);
    assert_eq!(looked.files, [".gitignore", "Cargo.toml"]);
}
