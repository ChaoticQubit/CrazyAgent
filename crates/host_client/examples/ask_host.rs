//! Makes one call to the running host as a plugin's screen does and gives the owner's answer to
//! what it asks, for a live run of the app that needs a thing its own screens failed to make.
//! Inputs, in this order: the installed app, whose neighbour is the host, the plugin, the
//! capability, its input as JSON and, for a call that asks for one, the folder or the key.
//! Output: the host's reply as JSON on stdout, and exit code 1 when it refuses.

use std::process::ExitCode;

use host_client::session::{Phase, Session, Timing};
use host_client::sidecar::{self, Link};
use serde_json::{Value, json};

/// Answers what the host asks the owner. Inputs: the session, the ask and the folder or the key.
/// Output: the answer of the call it held.
async fn agreed(session: &Session, ask: &Value, given: Option<String>) -> Value {
    let ticket = ask["ticket"].as_u64().unwrap_or_default();
    match (ask["kind"].as_str(), given) {
        (Some("folder"), Some(path)) => {
            let typed = session.type_folder(ticket, &path);
            if typed["failed"].is_string() {
                return json!({ "reply": { "refused": typed } });
            }
            session.settle(ticket, true, None).await
        }
        (Some("secret"), Some(key)) => session.settle(ticket, true, Some(key.into())).await,
        _ => session.settle(ticket, true, None).await,
    }
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    let mut given = std::env::args().skip(1);
    let (Some(app), Some(plugin), Some(capability), Some(input)) =
        (given.next(), given.next(), given.next(), given.next())
    else {
        eprintln!("ask_host <app> <plugin> <capability> <input> [folder or key]");
        return ExitCode::FAILURE;
    };
    let Ok(input) = serde_json::from_str::<Value>(&input) else {
        eprintln!("the input is no JSON");
        return ExitCode::FAILURE;
    };
    let (_host, link) = sidecar::open(Ok(app.into()));
    let endpoint = match link {
        Link::Serving(endpoint) => Ok(endpoint),
        Link::Failed(reason) => Err(reason),
    };
    let session = Session::new(endpoint, Box::new(|| false), Timing::default()).for_terminal();
    let mut answer = session.call(&plugin, Phase::Act, &capability, &input).await;
    if answer["ask"].is_object() {
        answer = agreed(&session, &answer["ask"], given.next()).await;
    }
    println!("{}", answer["reply"]);
    if answer["reply"].get("ok").is_some() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
