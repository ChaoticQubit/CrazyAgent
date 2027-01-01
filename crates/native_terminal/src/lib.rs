//! Terminals drawn natively over a web view. The caller feeds each view its program's output
//! and takes back what the owner typed; no terminal byte passes through the page.

#[cfg(any(test, target_os = "macos", windows))]
mod a11y;
#[cfg(target_os = "macos")]
mod clip;
mod codec;
#[cfg_attr(all(target_os = "linux", not(test)), expect(dead_code))]
mod event;
pub mod host;
#[cfg(any(test, target_os = "macos", windows))]
mod ime;
#[cfg(any(test, target_os = "linux", target_os = "macos", windows))]
#[cfg_attr(all(target_os = "linux", not(test)), expect(dead_code))]
mod keymap;
#[cfg(any(test, target_os = "linux"))]
#[cfg_attr(not(test), expect(dead_code))]
mod linux;
#[cfg(any(test, target_os = "linux", windows))]
#[cfg_attr(all(target_os = "linux", not(test)), expect(dead_code))]
mod mouse;
#[cfg_attr(all(target_os = "linux", not(test)), expect(dead_code))]
mod pane;
#[cfg(all(target_os = "macos", feature = "native-webdriver"))]
pub mod probe;
#[cfg(target_os = "macos")]
pub mod quit;
#[cfg_attr(all(target_os = "linux", not(test)), expect(dead_code))]
mod render;
mod screen;
pub mod style;
mod table;
mod turn;
#[cfg(target_os = "macos")]
mod view;
#[cfg(target_os = "macos")]
mod view_text;
#[cfg(target_os = "macos")]
pub mod webview;
#[cfg(windows)]
mod windows;

#[cfg(test)]
mod tests {
    fn focus_call(text: &str) -> Option<String> {
        let needles = [
            ["acti", "vate"].concat(),
            ["make", "KeyWindow"].concat(),
            ["make", "KeyAndOrderFront"].concat(),
            ["order", "FrontRegardless"].concat(),
        ];
        needles
            .into_iter()
            .find(|needle| text.contains(needle.as_str()))
    }

    fn scan(folder: &str, call: fn(&str) -> Option<String>) -> usize {
        let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(folder);
        let mut read = 0;
        for entry in std::fs::read_dir(&folder).expect("native folder") {
            let path = entry.expect("folder entry").path();
            if path.extension() != Some(std::ffi::OsStr::new("rs")) {
                continue;
            }
            let text = std::fs::read_to_string(&path).expect("source file");
            let shown = path.display();
            assert_eq!(call(&text), None, "{shown}");
            read += 1;
        }
        read
    }

    #[test]
    fn the_focus_scan_finds_a_planted_call() {
        let planted = format!("window.{}{}();", "makeKey", "Window");
        assert_eq!(
            focus_call(&planted).as_deref(),
            Some(planted[7..20].as_ref())
        );
        let app = format!("app.{}IgnoringOtherApps(true);", ["acti", "vate"].concat());
        assert!(focus_call(&app).is_some());
        assert_eq!(focus_call("window.setFrame(rect);"), None);
    }

    #[test]
    fn no_native_file_brings_the_app_forward_or_makes_a_window_key() {
        let read = scan("src", focus_call);
        assert!(read >= 14, "read {read} files");
    }

    #[test]
    fn no_host_platform_file_brings_the_app_forward_or_makes_a_window_key() {
        let read = scan("src/host", focus_call);
        assert!(read >= 2, "read {read} files");
    }

    #[test]
    fn no_linux_file_brings_the_app_forward_or_makes_a_window_key() {
        let read = scan("src/linux", focus_call);
        assert!(read >= 6, "read {read} files");
    }

    #[test]
    fn only_the_page_copy_command_writes_a_board_with_no_user_event() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let host = std::fs::read_to_string(root.join("host.rs")).expect("host.rs");
        let calls: Vec<usize> = host
            .match_indices(".write_command(")
            .map(|(at, _)| at)
            .collect();
        assert_eq!(calls.len(), 1, "host.rs calls write_command once");
        let arm = host
            .find("Command::Copy(output) => {")
            .expect("the page's Copy arm");
        let end = arm
            + host[arm..]
                .find("Command::Paste(")
                .expect("the arm after Copy");
        assert!(
            (arm..end).contains(&calls[0]),
            "the one write_command call is the page's Copy command"
        );
        let mut read = 0;
        for entry in std::fs::read_dir(root.join("host")).expect("host folder") {
            let path = entry.expect("folder entry").path();
            let text = std::fs::read_to_string(&path).expect("source file");
            assert!(
                !text.contains(".write_command("),
                "{} calls write_command",
                path.display()
            );
            read += 1;
        }
        assert!(read >= 2, "read {read} files");
    }
}
