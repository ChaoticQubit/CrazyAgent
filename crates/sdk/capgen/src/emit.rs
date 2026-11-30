use std::collections::BTreeSet;

use crazyagent_cap::{Capability, Event, File, Tier};
use kernel_plugin_host::permission::ENGINE_PLUGIN_KINDS;

use super::{Call, Kinds, Root, list, refuse, rust_type, take};
use crate::CapgenError;

/// The events a plugin-served capability declares, which its provider emits through the
/// gateway; a kernel capability's events are written by the engine and get no emit.
/// Input: the capability. Output: its events, none for a kernel capability.
fn emitted(capability: &Capability) -> &[Event] {
    if capability.tier == Tier::Kernel {
        &[]
    } else {
        &capability.emits
    }
}

/// Refuses the emits of a file that generated Rust or the engine cannot carry: an
/// engine-owned plugins kind on a plugin-tier capability, and a kind two capabilities of
/// the file declare or that names an item of the file. Inputs: the stem and the file.
/// Output: nothing, or `capgen_emits_engine_kind` or `capgen_name_collision`.
pub(super) fn check(stem: &str, file: &File) -> Result<(), CapgenError> {
    let mut kinds: BTreeSet<&str> = file
        .types
        .iter()
        .map(|item| item.name.as_str())
        .chain(file.enums.iter().map(|item| item.name.as_str()))
        .chain(file.handles.iter().map(|item| item.name.as_str()))
        .collect();
    for capability in &file.capabilities {
        for event in emitted(capability) {
            if ENGINE_PLUGIN_KINDS.contains(&event.kind.as_str()) {
                return Err(refuse(stem, "capgen_emits_engine_kind", event.kind.clone()));
            }
            if !kinds.insert(event.kind.as_str()) {
                return Err(refuse(stem, "capgen_name_collision", event.kind.clone()));
            }
        }
    }
    Ok(())
}

/// The snake name of a Pascal kind: an `_` before each upper letter but the first, all
/// lower. Input: the kind. Output: the snake name.
fn snake(kind: &str) -> String {
    let mut out = String::with_capacity(kind.len() + 4);
    for (index, letter) in kind.chars().enumerate() {
        if letter.is_ascii_uppercase() && index > 0 {
            out.push('_');
        }
        out.push(letter.to_ascii_lowercase());
    }
    out
}

/// The `Host` method that emits one kind of a stem. Inputs: the stem and the kind.
/// Output: `<stem>_emit_<kind in snake>`.
pub(super) fn method(stem: &str, kind: &str) -> String {
    format!("{stem}_emit_{}", snake(kind))
}

/// The `Host` method names every emit of the calls adds. Input: the calls. Output: the
/// names, in call then `.cap` order.
pub(super) fn methods(calls: &[Call<'_>]) -> Vec<String> {
    calls
        .iter()
        .flat_map(|call| {
            emitted(call.capability)
                .iter()
                .map(|event| method(call.stem, &event.kind))
        })
        .collect()
}

/// Whether a capability adds an emit to the `Host` trait. Input: the capability. Output:
/// true for a plugin-tier capability that declares an event.
pub(super) fn emits(capability: &Capability) -> bool {
    !emitted(capability).is_empty()
}

/// Writes the `Host` trait's emit methods of one call, each taking its typed body. Inputs:
/// the text, the call and the module to name the body through, if any. Output: the text
/// grows.
pub(super) fn host_methods(text: &mut String, call: &Call<'_>, module: Option<&str>) {
    for event in emitted(call.capability) {
        let body = module.map_or_else(
            || event.kind.clone(),
            |module| format!("{module}::{}", event.kind),
        );
        text.push_str(&format!(
            "\n    /// Emits {} ({}.cap) as the serving plugin. Inputs: the event body. Output:\n    /// nothing, or the refusal.\n",
            event.kind, call.stem
        ));
        text.push_str(&list(
            1,
            &format!("fn {}(", method(call.stem, &event.kind)),
            &["&self".to_owned(), format!("body: &{body}")],
            ") -> Result<(), Refusal>;",
        ));
    }
}

/// Writes the binding's emit methods of one call: each encodes its typed body as closed
/// JSON and runs `Caller::emit` with the kind. Inputs: the text, the call and the SDK
/// root. Output: the text grows.
pub(super) fn bound_methods(text: &mut String, call: &Call<'_>, root: &Root) {
    for event in emitted(call.capability) {
        text.push_str(&format!(
            "\n    /// Emits {} ({}.cap) through the gateway.\n\
             \x20   /// Inputs: the event body. Output: nothing, or the refusal.\n",
            event.kind, call.stem
        ));
        text.push_str(&list(
            1,
            &format!("fn {}(", method(call.stem, &event.kind)),
            &[
                "&self".to_owned(),
                format!("body: &{}::{}::{}", root.modules, call.stem, event.kind),
            ],
            ") -> Result<(), Refusal> {",
        ));
        text.push_str(&format!(
            "        self.caller.emit(\"{}\", &sdk::event_body(body))\n    }}\n",
            event.kind
        ));
    }
}

/// Whether a module writes an event body, and so needs serde. Input: the calls. Output:
/// true when one declares an emitted event.
pub(super) fn writes_bodies(calls: &[&Call<'_>]) -> bool {
    calls.iter().any(|call| emits(call.capability))
}

/// Writes one body type per emitted event of the calls: closed, encoded as JSON, `Copy`
/// when every field is. Inputs: the text, the stem, the calls, the file's kinds and the
/// names taken. Output: the text grows, or `capgen_name_collision`.
pub(super) fn bodies(
    text: &mut String,
    stem: &str,
    calls: &[&Call<'_>],
    kinds: &Kinds<'_>,
    taken: &mut BTreeSet<String>,
) -> Result<(), CapgenError> {
    for call in calls {
        for event in emitted(call.capability) {
            take(stem, taken, &event.kind)?;
            text.push_str(&format!(
                "\n/// Generated by capgen from {stem}.cap: the body of event {}.\n",
                event.kind
            ));
            let mut derives = vec!["Debug", "Clone"];
            if event.fields.iter().all(|field| kinds.copy(&field.ty)) {
                derives.push("Copy");
            }
            derives.extend(["PartialEq", "Eq", "Serialize", "Deserialize"]);
            text.push_str(&format!(
                "#[derive({})]\n#[serde(deny_unknown_fields)]\npub struct {} {{\n",
                derives.join(", "),
                event.kind
            ));
            for field in &event.fields {
                text.push_str(&format!(
                    "    pub {}: {},\n",
                    field.name,
                    rust_type(&field.ty, None)
                ));
            }
            text.push_str("}\n");
        }
    }
    Ok(())
}

/// Writes the function a serving plugin emits one event with: it hands the typed body to
/// its bound host. Inputs: the text, the stem, the calls and the names taken. Output: the
/// text grows, or `capgen_name_collision`.
pub(super) fn functions(
    text: &mut String,
    stem: &str,
    calls: &[&Call<'_>],
    taken: &mut BTreeSet<String>,
) -> Result<(), CapgenError> {
    for call in calls {
        for event in emitted(call.capability) {
            let name = format!("emit_{}", snake(&event.kind));
            take(stem, taken, &name)?;
            text.push_str(&format!(
                "\n/// Generated by capgen from {stem}.cap: emits {} as the serving plugin, inside a\n\
                 /// served call of a capability that declares it.\n\
                 /// Inputs: the host the kernel bound to the serving plugin and the body.\n\
                 /// Output: nothing, or the bus refusal.\n",
                event.kind
            ));
            text.push_str(&list(
                0,
                &format!("pub fn {name}("),
                &[
                    "host: &dyn Host".to_owned(),
                    format!("body: &{}", event.kind),
                ],
                ") -> Result<(), Refusal> {",
            ));
            text.push_str(&format!(
                "    host.{}(body)\n}}\n",
                method(stem, &event.kind)
            ));
        }
    }
    Ok(())
}
