use crate::linux::launch::own_git_rows::{Site, git};
use crate::linux::launch::*;
use std::fs;

/// More folders one in the other than a host may hold files open.
const LEVELS: usize = 600;

/// The app's own git puts a file far down back in a copy, and from there no held name of the
/// project's git folder can be changed.
#[test]
fn the_apps_git_checks_out_a_file_far_down_and_holds_every_name_from_there() {
    let site = Site::new();
    let below = vec!["d"; LEVELS].join("/");
    fs::create_dir_all(site.project.join(&below)).unwrap();
    fs::write(site.project.join(&below).join("file.txt"), "deep\n").unwrap();
    git(&site.project, &["add", "d"]);
    git(&site.project, &["commit", "-q", "-m", "deep"]);
    let launch = site.supervised(site.agent().adding_worktrees());
    let script = format!(
        r#"
copy="$P/.crazyagent/worktrees/two"
git -c core.hooksPath=/dev/null --git-dir "$P/.git" --work-tree "$P" \
    worktree add -q -b two -- "$copy" main || exit 1
cd "$copy/{below}" || exit 1
cat file.txt
up="{up}.git"
ls "$up" >/dev/null && echo there
for try in "echo x > $up/config" "echo x > $up/hooks/post-commit" "mv $up/hooks ." "mkdir .git"; do
    if (eval "$try") 2>/dev/null; then echo "$try"; fi
done
echo x > made && cat made
"#,
        up = "../".repeat(LEVELS + 3),
    );
    let asked = Instant::now();
    let (ended, printed, said) = site.run(&launch, &site.project, &script);
    println!(
        "the checkout of {LEVELS} folders took {:?}",
        asked.elapsed()
    );
    assert!(ended, "{printed}{said}");
    assert_eq!(printed, "deep\nthere\nx\n", "{said}");
    assert!(!site.project.join(".git/hooks/post-commit").exists());
}
