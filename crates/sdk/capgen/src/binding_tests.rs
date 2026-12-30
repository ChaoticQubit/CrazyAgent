use std::path::PathBuf;

use super::*;

/// Names a folder of the sdk tree. Input: its path below `crates/sdk`. Output: the folder.
fn sdk(path: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join(path)
}

/// The binding generated from the checked-in `.cap` files. Output: its one file.
fn binding_from_caps() -> Vec<(String, String)> {
    let loaded = load(&sdk("caps")).expect("the caps load");
    let borrowed: Vec<(&str, File)> = loaded
        .iter()
        .map(|(stem, file)| (stem.as_str(), file.clone()))
        .collect();
    binding(&borrowed).expect("the binding generates")
}

/// The shared none base generated from the checked-in `.cap` files. Output: its one file.
fn unprovided_from_caps() -> Vec<(String, String)> {
    let loaded = load(&sdk("caps")).expect("the caps load");
    let borrowed: Vec<(&str, File)> = loaded
        .iter()
        .map(|(stem, file)| (stem.as_str(), file.clone()))
        .collect();
    unprovided(&borrowed).expect("the none base generates")
}

/// The binding generated from in-test sources. Input: stems with sources. Output: the
/// text with every run of whitespace removed, so rows read past rustfmt's layout.
fn flat_binding(sources: &[(&str, &str)]) -> String {
    let parsed: Vec<(&str, File)> = sources
        .iter()
        .map(|(stem, source)| {
            (
                *stem,
                crazyagent_cap::parse_as(stem, source).expect("parses"),
            )
        })
        .collect();
    let files = binding(&parsed).expect("the binding generates");
    assert_eq!(files.len(), 1);
    files[0].1.split_whitespace().collect()
}

#[test]
fn host_mod_rs_equals_capgen_output() {
    let mut files = binding_from_caps();
    files.extend(unprovided_from_caps());
    assert_eq!(
        files
            .iter()
            .map(|(path, _)| path.as_str())
            .collect::<Vec<_>>(),
        ["mod.rs", "unprovided.rs"]
    );
    assert_eq!(
        drift(&sdk("host/src/generated"), &files),
        Vec::<String>::new()
    );
}

/// The stems the prod binding serves through a plugin, not through a kernel provider.
const SERVED: [&str; 13] = [
    "agent_desk",
    "app_settings",
    "context",
    "github",
    "harness",
    "installer",
    "mcp",
    "memory",
    "model",
    "packs",
    "projects",
    "setup",
    "workflow",
];

/// The none base implements every kernel namespace's provider for `Unprovided`, one method
/// per capability, each answering the provider-absent refusal, and `Providers::NONE` names
/// every `Providers` field with it; the namespaces come from the checked-in `.cap` files.
#[test]
fn the_host_binding_has_an_unprovided_base_for_every_kernel_namespace() {
    let loaded = load(&sdk("caps")).expect("the caps load");
    let files = unprovided_from_caps();
    assert_eq!(files.len(), 1);
    let flat: String = files[0].1.split_whitespace().collect();
    let mut provided: Vec<(&str, &File)> = loaded
        .iter()
        .filter(|(stem, _)| !SERVED.contains(&stem.as_str()))
        .map(|(stem, file)| (stem.as_str(), file))
        .collect();
    provided.sort_unstable_by_key(|(stem, _)| *stem);
    assert!(provided.len() >= 6);
    let mut methods = 0;
    for (stem, file) in &provided {
        let header = format!("impl{stem}::ProvideforUnprovided{{");
        assert_eq!(flat.matches(&header).count(), 1, "{header}");
        for capability in &file.capabilities {
            let function = capability.name[stem.len() + 1..].replace('.', "_");
            let method = format!("fn{function}(");
            assert!(flat.contains(&method), "{stem}: {method}");
            methods += 1;
        }
    }
    assert!(methods >= provided.len());
    assert_eq!(flat.matches("Err(unprovided())").count(), methods);
    let fields: String = provided
        .iter()
        .map(|(stem, _)| format!("{stem}:&Unprovided,"))
        .collect();
    let none = format!("pubconstNONE:Self=Providers{{{fields}}};");
    assert!(flat.contains(&none), "{none}");
    assert_eq!(flat.matches("implProviders<'static>{").count(), 1);
    assert!(flat.contains("code:\"cap_provider_absent\""));
}

#[test]
fn the_host_binding_is_generated_for_every_capability() {
    let loaded = load(&sdk("caps")).expect("the caps load");
    let files = binding_from_caps();
    let flat = files[0]
        .1
        .split_whitespace()
        .collect::<String>()
        .replace("(&self,)->", "(&self)->");
    let mut stems: Vec<&str> = loaded.iter().map(|(stem, _)| stem.as_str()).collect();
    stems.sort_unstable();
    assert!(stems.len() >= 6);
    let joined = stems.join(",");
    let used = format!("usebus_gateway::Caller;usesdk::Refusal;usesdk::generated::{{{joined}}};");
    let wrapped =
        format!("usebus_gateway::Caller;usesdk::Refusal;usesdk::generated::{{{joined},}};");
    assert!(
        flat.starts_with(&used) || flat.starts_with(&wrapped),
        "{used} or {wrapped}"
    );
    assert!(stems.contains(&"model"));
    assert!(stems.contains(&"projects"));
    let provided: Vec<&str> = stems
        .iter()
        .copied()
        .filter(|stem| !SERVED.contains(stem))
        .collect();
    let fields: String = provided
        .iter()
        .map(|stem| format!("pub{stem}:&'pdyn{stem}::Provide,"))
        .collect();
    let providers = format!("pubstructProviders<'p>{{{fields}}}");
    assert!(flat.contains(&providers), "{providers}");
    assert!(!flat.contains("pubmodel:&'pdynmodel::Provide"));
    assert!(!flat.contains("pubprojects:&'pdynprojects::Provide"));
    assert!(flat.contains(
        "pubstructBound<'g,'p>{caller:Caller<'g>,providers:&'pProviders<'p>,served:&'pServed<'p>,}"
    ));
    let mut count = 0;
    let mut served = 0;
    for (stem, file) in &loaded {
        if SERVED.contains(&stem.as_str()) {
            served += file.capabilities.len();
            continue;
        }
        for capability in &file.capabilities {
            let function = capability.name[stem.len() + 1..].replace('.', "_");
            let constant = function.to_ascii_uppercase();
            let (signature, provided) = if capability.inputs.is_empty() {
                (
                    format!("fn{stem}_{function}(&self)->"),
                    format!("self.providers.{stem}.{function}(self.caller.plugin())"),
                )
            } else {
                (
                    format!("fn{stem}_{function}(&self,"),
                    format!("self.providers.{stem}.{function}(self.caller.plugin(),"),
                )
            };
            let checked_output = match capability.output.as_ref() {
                Some(ty) if !crate::rust::as_reference(ty) => {
                    format!("|output|{stem}::check_{function}_output(output),)")
                }
                _ => format!("{stem}::check_{function}_output,)"),
            };
            for part in [
                signature,
                format!("self.caller.call(&{stem}::{constant},"),
                format!("{stem}::check_{function}_input"),
                provided,
                checked_output,
            ] {
                assert!(flat.contains(&part), "{part}");
            }
            count += 1;
        }
    }
    assert!(count > 0);
    assert!(
        loaded
            .iter()
            .flat_map(|(_, file)| &file.capabilities)
            .any(|capability| capability.inputs.is_empty()),
        "no capability without inputs"
    );
    assert_eq!(flat.matches("self.caller.call(").count(), count);
    assert_eq!(served, 212);
    assert_eq!(flat.matches("self.caller.serve(").count(), served);
    assert!(flat.contains(
        "fnsettings_save_quit(&self,settings:sdk::generated::settings::QuitSettings,)->Result<(),Refusal>{self.caller.call(&settings::SAVE_QUIT,settings,settings::check_save_quit_input,|settings|{self.providers.settings.save_quit(self.caller.plugin(),settings)},settings::check_save_quit_output,)}"
    ));
    assert!(flat.contains(
        "fnsecrets_find(&self,name:alloc::string::String,)->Result<core::option::Option<sdk::generated::secrets::Secret>,Refusal>{self.caller.call(&secrets::FIND,name,|name|secrets::check_find_input(name),|name|self.providers.secrets.find(self.caller.plugin(),name),secrets::check_find_output,)}"
    ));
}

#[test]
fn a_call_taking_a_foreign_handle_binds_its_inputs_as_one_tuple() {
    let flat = flat_binding(&[
        (
            "net",
            "type Ring { keys: list<secrets.Secret> }\ncapability net.send(keys: list<secrets.Secret>, ring: Ring, s: secrets.Secret) -> unit tier: kernel needs: net.send access: read words: \"w\"",
        ),
        ("secrets", "handle Secret"),
    ]);
    assert!(
        flat.starts_with("usebus_gateway::Caller;usesdk::Refusal;usesdk::generated::net;"),
        "{flat}"
    );
    assert!(
        flat.contains("pubstructProviders<'p>{pubnet:&'pdynnet::Provide,}"),
        "{flat}"
    );
    assert!(flat.contains(
        "fnnet_send(&self,keys:alloc::vec::Vec<sdk::generated::secrets::Secret>,ring:sdk::generated::net::Ring,s:sdk::generated::secrets::Secret,)->Result<(),Refusal>{self.caller.call(&net::SEND,(keys,ring,s),|(keys,ring,s)|net::check_send_input(keys,ring,s),|(keys,ring,s)|self.providers.net.send(self.caller.plugin(),keys,ring,s),net::check_send_output,)}"
    ), "{flat}");
}

#[test]
fn a_call_without_inputs_binds_the_unit_value() {
    let flat = flat_binding(&[(
        "clock",
        "capability clock.now() -> u64 tier: kernel needs: clock.read access: read words: \"w\"",
    )]);
    assert!(flat.contains(
        "fnclock_now(&self)->Result<u64,Refusal>{self.caller.call(&clock::NOW,(),|_|clock::check_now_input(),|_|self.providers.clock.now(self.caller.plugin()),clock::check_now_output,)}"
    ), "{flat}");
}

#[test]
fn a_binding_with_no_capability_is_refused() {
    let parsed = vec![(
        "secrets",
        crazyagent_cap::parse_as("secrets", "handle Secret").expect("parses"),
    )];
    assert_eq!(binding(&parsed).unwrap_err().code, "capgen_no_capability");
}

/// The fixture binding generated from `capgen/fixture_served`. Output: its one file.
fn served_binding() -> Vec<(String, String)> {
    let loaded = load(&sdk("capgen/fixture_served")).expect("the fixture loads");
    let borrowed: Vec<(&str, File)> = loaded
        .iter()
        .map(|(stem, file)| (stem.as_str(), file.clone()))
        .collect();
    test_binding(&borrowed).expect("the fixture binding generates")
}

#[test]
fn the_fixture_binding_equals_capgen_output() {
    let files = served_binding();
    assert_eq!(
        files
            .iter()
            .map(|(path, _)| path.as_str())
            .collect::<Vec<_>>(),
        ["mod.rs"]
    );
    assert_eq!(
        drift(&sdk("host/src/fixture_served"), &files),
        Vec::<String>::new()
    );
}

#[test]
fn the_binding_writes_served_unserved_and_bound_serving_only_with_a_served_stem() {
    let kernel_only = flat_binding(&[(
        "clock",
        "capability clock.now() -> u64 tier: kernel needs: clock.read access: read words: \"w\"",
    )]);
    for absent in ["Served", "Unserved", "fnserving(", "served:", "::Serve"] {
        assert!(!kernel_only.contains(absent), "{absent}");
    }
    let prod: String = binding_from_caps()[0].1.split_whitespace().collect();
    assert!(
        prod.contains(
            "pubstructServed<'p>{pubagent_desk:&'pdynagent_desk::Serve,pubapp_settings:&'pdynapp_settings::Serve,pubcontext:&'pdyncontext::Serve,pubgithub:&'pdyngithub::Serve,pubharness:&'pdynharness::Serve,pubinstaller:&'pdyninstaller::Serve,pubmcp:&'pdynmcp::Serve,pubmemory:&'pdynmemory::Serve,pubmodel:&'pdynmodel::Serve,pubpacks:&'pdynpacks::Serve,pubprojects:&'pdynprojects::Serve,pubsetup:&'pdynsetup::Serve,pubworkflow:&'pdynworkflow::Serve,}"
        ),
        "{prod}"
    );
    assert!(
        prod.contains(
            "pubconstNONE:Served<'static>=Served{agent_desk:&Unserved,app_settings:&Unserved,context:&Unserved,github:&Unserved,harness:&Unserved,installer:&Unserved,mcp:&Unserved,memory:&Unserved,model:&Unserved,packs:&Unserved,projects:&Unserved,setup:&Unserved,workflow:&Unserved,};"
        )
    );
    for capability in ["ACCOUNTS", "PICK", "USAGE"] {
        assert_eq!(
            prod.matches(&format!("self.caller.serve(&model::{capability},"))
                .count(),
            1
        );
    }
    assert_eq!(
        prod.matches("self.caller.serve(&projects::LIST,").count(),
        1
    );
    assert_eq!(
        prod.matches("self.caller.serve(&projects::CARDS,").count(),
        1
    );
    for call in [
        "context::BUNDLE",
        "context::SAVE_SETTINGS",
        "context::REGISTER_SOURCE",
        "context::SEARCH",
    ] {
        assert_eq!(
            prod.matches(&format!("self.caller.serve(&{call},")).count(),
            1,
            "{call}"
        );
    }
    assert_eq!(prod.matches("self.caller.serve(").count(), 212);
    let flat: String = served_binding()[0].1.split_whitespace().collect();
    assert!(
        flat.starts_with(
            "usebus_gateway::Caller;usesdk::Refusal;usesdk::fixture_served::{clock,echo,note,tick};"
        ),
        "{flat}"
    );
    for part in [
        "pubstructProviders<'p>{pubclock:&'pdynclock::Provide,}",
        "pubstructServed<'p>{pubecho:&'pdynecho::Serve,pubnote:&'pdynnote::Serve,pubtick:&'pdyntick::Serve,}",
        "pubstructUnserved;",
        "implecho::ServeforUnserved{fnping(&self,_host:&dynsdk::fixture_served::host::Host,_caller:&'staticstr,_n:u32,)->Result<u32,Refusal>{Err(Refusal::Failed{code:\"capability_unserved\".into(),})}}",
        "impltick::ServeforUnserved{fncount(&self,_host:&dynsdk::fixture_served::host::Host,_caller:&'staticstr,)->Result<u32,Refusal>{Err(Refusal::Failed{code:\"capability_unserved\".into(),})}}",
        "implServed<'static>{",
        "pubconstNONE:Served<'static>=Served{echo:&Unserved,note:&Unserved,tick:&Unserved,};",
        "pubstructBound<'g,'p>{caller:Caller<'g>,providers:&'pProviders<'p>,served:&'pServed<'p>,}",
        "pubfnnew(caller:Caller<'g>,providers:&'pProviders<'p>)->Self{Self{caller,providers,served:&Served::NONE,}}",
        "pubfnserving(caller:Caller<'g>,providers:&'pProviders<'p>,served:&'pServed<'p>,)->Self{Self{caller,providers,served,}}",
        "implsdk::fixture_served::host::HostforBound<'_,'_>{",
    ] {
        assert!(flat.contains(part), "{part}\n{flat}");
    }
}

#[test]
fn a_served_method_calls_caller_serve_and_a_fresh_bound() {
    let flat: String = served_binding()[0].1.split_whitespace().collect();
    for part in [
        "fnecho_ping(&self,n:u32)->Result<u32,Refusal>{self.caller.serve(&echo::PING,n,echo::check_ping_input,|provider,n|{lethost=Bound{caller:provider,providers:self.providers,served:self.served,};self.served.echo.ping(&host,self.caller.plugin(),n)},echo::check_ping_output,)}",
        "fntick_count(&self)->Result<u32,Refusal>{self.caller.serve(&tick::COUNT,(),|_|tick::check_count_input(),|provider,_|{lethost=Bound{caller:provider,providers:self.providers,served:self.served,};self.served.tick.count(&host,self.caller.plugin())},tick::check_count_output,)}",
        "fnclock_now(&self)->Result<u64,Refusal>{self.caller.call(&clock::NOW,(),|_|clock::check_now_input(),|_|self.providers.clock.now(self.caller.plugin()),clock::check_now_output,)}",
    ] {
        assert!(flat.contains(part), "{part}\n{flat}");
    }
    assert_eq!(flat.matches("self.caller.serve(").count(), 5);
    assert_eq!(flat.matches("self.caller.call(").count(), 1);
    assert_eq!(flat.matches("self.caller.plugin()").count(), 6, "{flat}");
}

#[test]
fn a_binding_with_no_kernel_stem_is_refused() {
    let parsed = vec![(
        "echo",
        crazyagent_cap::parse_as(
            "echo",
            "capability echo.ping() -> unit tier: t1 needs: echo.call access: read words: \"w\"",
        )
        .expect("parses"),
    )];
    match test_binding(&parsed) {
        Ok(files) => panic!("generated, expected a refusal: {files:?}"),
        Err(error) => assert_eq!(error.code, "capgen_no_provided_stem"),
    }
}

#[test]
fn capgen_writes_the_typed_emit_for_a_served_capability() {
    let loaded = load(&sdk("capgen/fixture_served")).expect("the fixture loads");
    let borrowed: Vec<(&str, File)> = loaded
        .iter()
        .map(|(stem, file)| (stem.as_str(), file.clone()))
        .collect();
    let sdk_files = crate::rust(&borrowed).expect("the fixture generates");
    let text = |path: &str| -> String {
        sdk_files
            .iter()
            .find(|(name, _)| name == path)
            .map(|(_, text)| text.split_whitespace().collect())
            .unwrap_or_else(|| panic!("no {path}"))
    };
    let note = text("note.rs");
    for part in [
        "pubconstWRITE:Capability=Capability{name:\"note.write\",tier:Tier::T1,needs:\"note.call\",access:Access::Write,emits:&[\"NoteWritten\"],};",
        "pubconstCLEAR:Capability=Capability{name:\"note.clear\",tier:Tier::T1,needs:\"note.call\",access:Access::Write,emits:&[\"NoteCleared\"],};",
        "pubconstPEEK:Capability=Capability{name:\"note.peek\",tier:Tier::T1,needs:\"note.call\",access:Access::Read,emits:&[],};",
        "#[derive(Debug,Clone,PartialEq,Eq,Serialize,Deserialize)]#[serde(deny_unknown_fields)]pubstructNoteWritten{pubtext:alloc::string::String,}",
        "#[derive(Debug,Clone,Copy,PartialEq,Eq,Serialize,Deserialize)]#[serde(deny_unknown_fields)]pubstructNoteCleared{pubat:u64,}",
        "pubfnemit_note_written(host:&dynHost,body:&NoteWritten)->Result<(),Refusal>{host.note_emit_note_written(body)}",
        "pubfnemit_note_cleared(host:&dynHost,body:&NoteCleared)->Result<(),Refusal>{host.note_emit_note_cleared(body)}",
    ] {
        assert!(note.contains(part), "{part}\n{note}");
    }
    assert!(text("clock.rs").contains("emits:&[],"));
    assert!(!text("clock.rs").contains("fnemit_"));
    let host = text("host.rs");
    for part in [
        "fnnote_emit_note_written(&self,body:&note::NoteWritten)->Result<(),Refusal>;",
        "fnnote_emit_note_cleared(&self,body:&note::NoteCleared)->Result<(),Refusal>;",
    ] {
        assert!(host.contains(part), "{part}\n{host}");
    }
    let flat: String = served_binding()[0].1.split_whitespace().collect();
    for part in [
        "fnnote_emit_note_written(&self,body:&sdk::fixture_served::note::NoteWritten,)->Result<(),Refusal>{self.caller.emit(\"NoteWritten\",&sdk::event_body(body))}",
        "fnnote_emit_note_cleared(&self,body:&sdk::fixture_served::note::NoteCleared,)->Result<(),Refusal>{self.caller.emit(\"NoteCleared\",&sdk::event_body(body))}",
    ] {
        assert!(flat.contains(part), "{part}\n{flat}");
    }
    assert_eq!(flat.matches("self.caller.emit(").count(), 2);
}

#[test]
fn capgen_writes_a_typed_emit_batch_per_emitting_stem() {
    let loaded = load(&sdk("capgen/fixture_served")).expect("the fixture loads");
    let borrowed: Vec<(&str, File)> = loaded
        .iter()
        .map(|(stem, file)| (stem.as_str(), file.clone()))
        .collect();
    let sdk_files = crate::rust(&borrowed).expect("the fixture generates");
    let text = |path: &str| -> String {
        sdk_files
            .iter()
            .find(|(name, _)| name == path)
            .map(|(_, text)| text.split_whitespace().collect())
            .unwrap_or_else(|| panic!("no {path}"))
    };
    let note = text("note.rs");
    for part in [
        "#[derive(Debug,Clone,PartialEq,Eq)]pubenumEmitted{NoteWritten(NoteWritten),NoteCleared(NoteCleared),}",
        "pubfnemit_batch(host:&dynHost,events:&[Emitted])->Result<(),Refusal>{host.note_emit_batch(events)}",
    ] {
        assert!(note.contains(part), "{part}\n{note}");
    }
    assert!(!text("clock.rs").contains("Emitted"));
    let host = text("host.rs");
    assert!(
        host.contains("fnnote_emit_batch(&self,events:&[note::Emitted])->Result<(),Refusal>;"),
        "{host}"
    );
    assert_eq!(host.matches("_emit_batch(").count(), 1);
    let flat: String = served_binding()[0].1.split_whitespace().collect();
    for part in [
        "sdk::fixture_served::note::Emitted::NoteWritten(body)=>{(\"NoteWritten\",sdk::event_body(body))}",
        "sdk::fixture_served::note::Emitted::NoteCleared(body)=>{(\"NoteCleared\",sdk::event_body(body))}",
        "self.caller.emit_batch(&batch)",
    ] {
        assert!(flat.contains(part), "{part}\n{flat}");
    }
    assert_eq!(flat.matches("self.caller.emit_batch(").count(), 1);
}

#[test]
fn the_generated_subscriber_has_one_method_per_emitted_kind() {
    let loaded = load(&sdk("capgen/fixture_served")).expect("the fixture loads");
    let borrowed: Vec<(&str, File)> = loaded
        .iter()
        .map(|(stem, file)| (stem.as_str(), file.clone()))
        .collect();
    let sdk_files = crate::rust(&borrowed).expect("the fixture generates");
    let flat = |path: &str| -> String {
        sdk_files
            .iter()
            .find(|(name, _)| name == path)
            .map(|(_, text)| text.split_whitespace().collect())
            .unwrap_or_else(|| panic!("no {path}"))
    };
    let note = flat("note.rs");
    for part in [
        "pubtraitSubscriber{",
        "fnon_note_written(&self,host:&dynHost,seq:u64,event:&NoteWritten",
        "fnon_note_cleared(&self,host:&dynHost,seq:u64,event:&NoteCleared",
        "fnon_pruned(&self,host:&dynHost,seq:u64,kind:&str",
        "pubfndeliver(subscriber:&dynSubscriber,host:&dynHost,seq:u64,kind:&str,body:Option<&[u8]>",
    ] {
        assert!(note.contains(part), "{part}\n{note}");
    }
    assert_eq!(note.matches("fnon_").count(), 3, "{note}");
    for quiet in ["clock.rs", "echo.rs", "tick.rs"] {
        assert!(!flat(quiet).contains("Subscriber"), "{quiet}");
    }
    let caps = load(&sdk("caps")).expect("the caps load");
    let borrowed: Vec<(&str, File)> = caps
        .iter()
        .map(|(stem, file)| (stem.as_str(), file.clone()))
        .collect();
    let mut emitting = 0;
    for (path, text) in crate::rust(&borrowed).expect("the caps generate") {
        let stem = path.strip_suffix(".rs").unwrap_or(&path);
        let emits = caps.iter().any(|(name, file)| {
            name == stem
                && file.capabilities.iter().any(|capability| {
                    capability.tier != crazyagent_cap::Tier::Kernel && !capability.emits.is_empty()
                })
        });
        emitting += usize::from(emits);
        assert_eq!(text.contains("Subscriber"), emits, "{path}");
    }
    assert!(
        emitting > 0,
        "no shipped cap emits, so the row proves only one side"
    );
}
