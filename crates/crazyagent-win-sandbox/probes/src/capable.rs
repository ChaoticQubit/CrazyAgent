use crate::case::{Case, system};
use crate::console::Screen;
use crate::entries::{Place, add, remove};
use crate::programs::{compare, places, watched};
use crate::sys::{Launch, acting_as, capability, job, launch};
use std::time::Duration;

const NAME: &str = "crazyagent.probe.agent";
const LIMIT: Duration = Duration::from_secs(120);

/// What Windows answers one container for each place, asked with the token of an idle program
/// started in it.
fn asked(container: &str, own: Option<&[u8]>, places: &[Place]) -> Result<Vec<String>, String> {
    let container = crazyagent_win_sandbox::container_sid(container).expect("a container SID");
    let screen = Screen::new()?;
    let job = job().map_err(|code| format!("job=error-{code}"))?;
    let start = Launch {
        program: &system("cmd.exe"),
        args: &["/d", "/k"],
        folder: &system(""),
        container: Some(&container),
        capability: own,
        before: None,
        console: screen.console,
        empty_handles: true,
    };
    let (process, _) =
        launch(&start, &job).map_err(|(step, code)| format!("{step}=error-{code}"))?;
    let answers = acting_as(&process, || places.iter().map(Place::opens).collect());
    drop(job);
    screen.close();
    answers.map_err(|code| format!("as-token=error-{code}"))
}

/// Whether an entry that names one capability of our own lets in only a container that carries
/// it: each place asked by our container with it and without it, and by another container that
/// stands for another packaged app. Every entry is taken back.
pub fn all(helper: &str) {
    let [case, other] = ["capable", "capable-other"].map(|name| Case::new(name, &[]));
    let own = capability(NAME).expect("a capability SID");
    let before = watched();
    for (name, case) in [("box", &case), ("other-box", &other)] {
        println!("PROBE 9.{name} {}", case.warm(helper, LIMIT).line());
    }
    let held = places(&case, &[], &own);
    let ask = |name: &str, case: &Case, own: Option<&[u8]>| match asked(&case.container, own, &held)
    {
        Err(why) => println!("PROBE 9.{name} {why}"),
        Ok(answers) => {
            println!("PROBE 9.{name} asked={}", answers.len());
            for (place, answer) in held.iter().zip(answers) {
                println!("PROBE 9.{name}.{} {answer}", place.path);
            }
        }
    };
    ask("before", &case, Some(&own));
    for place in &held {
        println!("PROBE 9.add.{} {}", place.path, add(place));
    }
    ask("with", &case, Some(&own));
    ask("without", &case, None);
    ask("other", &other, None);
    for (name, case) in [("box-after", &case), ("other-box-after", &other)] {
        println!("PROBE 9.{name} {}", case.release());
    }
    for place in &held {
        println!("PROBE 9.remove.{} {}", place.path, remove(place));
    }
    compare("9", &before);
}
