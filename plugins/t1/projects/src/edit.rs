use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use sdk::Refusal;
use sdk::generated::projects::{HomeStatus, ProjectPlatform, ProjectView, SetupFields};
use sdk::generated::{fs, storage};

use crate::page::{HEAD, NAME_BYTES_MAX, decode, encode, is_id, rejected};
use crate::record::{Reader, Writer};
use crate::{found_folders, plain};

/// The key prefix of a project's setup record; the project id follows it.
const SETUP: &str = "s/";

/// The most bytes a project's description holds, as in 2.4.4.
const ABOUT_BYTES_MAX: usize = 8_192;

/// The most tech stack entries one setup holds.
const TECH_ENTRIES_MAX: usize = 32;

/// The most bytes one tech stack entry, research kind or pool id holds.
const ENTRY_BYTES_MAX: usize = 64;

/// The most research kinds one setup holds.
const RESEARCH_MAX: usize = 8;

/// The most bytes of a folder's name kept in a project id, before the name's hash.
const SLUG_BYTES_MAX: usize = 100;

/// The platforms in the order a setup record numbers them.
const PLATFORMS: [ProjectPlatform; 6] = [
    ProjectPlatform::Website,
    ProjectPlatform::MobileApp,
    ProjectPlatform::DesktopApp,
    ProjectPlatform::Cli,
    ProjectPlatform::ApiBackend,
    ProjectPlatform::Other,
];

/// The one page that is told where the projects folder is.
const HOME_PAGE: &str = "settings-ui";

/// Whether the owner's projects folder is set and readable, read through `fs.watch_home`.
/// The folder's path is answered to the Settings page alone. Inputs: the plugin's host and
/// the calling plugin's id. Output: the status, or the bus refusal other than `fs_home_unset`.
pub fn home(host: &dyn sdk::Host, caller: &str) -> Result<HomeStatus, Refusal> {
    match fs::watch_home(host, None, 1) {
        Ok(page) => Ok(HomeStatus {
            set: true,
            readable: page.readable,
            unfinished: page.unfinished,
            path: page.path.filter(|_| caller == HOME_PAGE),
        }),
        Err(Refusal::Failed { code }) if code == "fs_home_unset" => Ok(HomeStatus {
            set: false,
            readable: false,
            unfinished: false,
            path: None,
        }),
        Err(refusal) => Err(refusal),
    }
}

/// Adds a folder of the owner's projects home as a project. The folder must be one the
/// kernel lists there, so the caller names no path; the plugin keeps its name only. Adding
/// the same folder again answers the project it made. Inputs: the plugin's host and the
/// folder name. Output: the project, `fs_scope` for a name that is not one plain part,
/// `projects_folder_unknown` for a folder the home does not list, `projects_exists` when
/// another name holds the id, or the refusal.
pub fn adopt(host: &dyn sdk::Host, folder: String) -> Result<ProjectView, Refusal> {
    if !plain(&folder) || folder.len() > NAME_BYTES_MAX || folder.chars().any(char::is_control) {
        return Err(rejected("fs_scope"));
    }
    let found = found_folders(host)?;
    if !found.folders.contains(&folder) {
        return Err(rejected("projects_folder_unknown"));
    }
    let repository_count = u16::from(found.repositories.contains(&folder));
    let id = id_for(&folder);
    let key = format!("{HEAD}{id}");
    if let Some(bytes) = storage::get(host, key.clone())? {
        let row = decode(&id, &bytes)?;
        if row.name != folder {
            return Err(rejected("projects_exists"));
        }
        return Ok(ProjectView {
            name: crate::name::shown(host, &row.id, &row.name)?,
            id: row.id,
            repository_count: row.repository_count,
        });
    }
    storage::put(host, key, encode(&id, &folder, repository_count))?;
    Ok(ProjectView {
        name: crate::name::shown(host, &id, &folder)?,
        id,
        repository_count,
    })
}

/// The id of the project made from a folder: the name in lowercase letters, digits and
/// `-`, cut to `SLUG_BYTES_MAX`, then the FNV-1a hash of the whole name. Input: the name.
/// Output: the id.
fn id_for(name: &str) -> String {
    let slug: String = name
        .chars()
        .take(SLUG_BYTES_MAX)
        .map(|c| match c.to_ascii_lowercase() {
            c @ ('a'..='z' | '0'..='9') => c,
            _ => '-',
        })
        .collect();
    let hash = name.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    });
    let id = format!("{slug}-{hash:016x}");
    assert!(is_id(&id));
    id
}

/// Refuses an id that is not one, or that no head record holds. Inputs: the plugin's host
/// and the id. Output: `projects_id_invalid`, `projects_unknown` or the bus refusal.
pub(crate) fn registered(host: &dyn sdk::Host, project: &str) -> Result<(), Refusal> {
    if !is_id(project) {
        return Err(rejected("projects_id_invalid"));
    }
    match storage::get(host, format!("{HEAD}{project}"))? {
        Some(bytes) => decode(project, &bytes).map(drop),
        None => Err(rejected("projects_unknown")),
    }
}

/// Reads a project's setup; a project never set up reads empty. Inputs: the plugin's host
/// and the project id. Output: the fields, `projects_unknown`, `projects_record_invalid`
/// or the bus refusal.
pub fn setup(host: &dyn sdk::Host, project: String) -> Result<SetupFields, Refusal> {
    registered(host, &project)?;
    let Some(bytes) = storage::get(host, format!("{SETUP}{project}"))? else {
        return Ok(SetupFields {
            about: String::new(),
            tech_stack: Vec::new(),
            platforms: Vec::new(),
            research: Vec::new(),
            pool: None,
        });
    };
    let mut read = Reader::new(&bytes)?;
    let about = read.text()?;
    let tech_stack = read.texts()?;
    let platforms = (0..read.byte()?)
        .map(|_| {
            let number = usize::from(read.byte()?);
            PLATFORMS
                .get(number)
                .copied()
                .ok_or_else(crate::page::record_invalid)
        })
        .collect::<Result<Vec<_>, _>>()?;
    let research = read.texts()?;
    let pool = Some(read.text()?).filter(|pool| !pool.is_empty());
    read.end()?;
    Ok(SetupFields {
        about,
        tech_stack,
        platforms,
        research,
        pool,
    })
}

/// Saves a project's setup over the one it had. Inputs: the plugin's host, the project id
/// and the fields. Output: nothing, `projects_unknown`, a `project_about_invalid`,
/// `tech_stack_too_long`, `tech_stack_entry_invalid`, `platforms_duplicate`,
/// `research_invalid` or `pool_invalid` rejection, or the bus refusal.
pub fn save_setup(
    host: &dyn sdk::Host,
    project: String,
    fields: SetupFields,
) -> Result<(), Refusal> {
    check(&fields)?;
    registered(host, &project)?;
    let mut record = Writer::new();
    record.text(&fields.about);
    record.texts(&fields.tech_stack);
    record.byte(u8::try_from(fields.platforms.len()).expect("checked platforms fit a u8"));
    for platform in &fields.platforms {
        let number = PLATFORMS.iter().position(|known| known == platform);
        let number = number.expect("every platform is numbered");
        record.byte(u8::try_from(number).expect("six platforms fit a u8"));
    }
    record.texts(&fields.research);
    record.text(fields.pool.as_deref().unwrap_or(""));
    storage::put(host, format!("{SETUP}{project}"), record.finish())
}

/// Whether a short entry is 1 to `ENTRY_BYTES_MAX` bytes with no control character.
fn entry(text: &str) -> bool {
    !text.trim().is_empty() && text.len() <= ENTRY_BYTES_MAX && !text.chars().any(char::is_control)
}

/// Checks a setup's bounds. Input: the fields. Output: nothing, or the rejection
/// `save_setup` names.
fn check(fields: &SetupFields) -> Result<(), Refusal> {
    let about = &fields.about;
    if about.len() > ABOUT_BYTES_MAX
        || about
            .chars()
            .any(|c| c.is_control() && c != '\n' && c != '\t')
    {
        return Err(rejected("project_about_invalid"));
    }
    if fields.tech_stack.len() > TECH_ENTRIES_MAX {
        return Err(rejected("tech_stack_too_long"));
    }
    if !fields.tech_stack.iter().all(|one| entry(one)) || repeats(&fields.tech_stack) {
        return Err(rejected("tech_stack_entry_invalid"));
    }
    if repeats(&fields.platforms) {
        return Err(rejected("platforms_duplicate"));
    }
    if fields.research.len() > RESEARCH_MAX
        || !fields.research.iter().all(|one| entry(one))
        || repeats(&fields.research)
    {
        return Err(rejected("research_invalid"));
    }
    if fields.pool.as_deref().is_some_and(|pool| !entry(pool)) {
        return Err(rejected("pool_invalid"));
    }
    Ok(())
}

/// Whether a list holds a value twice.
fn repeats<T: PartialEq>(values: &[T]) -> bool {
    values
        .iter()
        .enumerate()
        .any(|(at, value)| values[..at].contains(value))
}

/// Forgets a project: its overview records and setup first, then its head, so a repeat finishes a removal that
/// stopped between them. Its folder and files stay on disk. Inputs: the plugin's host and
/// the project id. Output: whether the project was there, `projects_id_invalid` or the bus
/// refusal.
pub fn remove(host: &dyn sdk::Host, project: String) -> Result<bool, Refusal> {
    if !is_id(&project) {
        return Err(rejected("projects_id_invalid"));
    }
    crate::overview::forget(host, &project)?;
    crate::plan::forget(host, &project)?;
    crate::name::forget(host, &project)?;
    storage::remove(host, format!("{SETUP}{project}"))?;
    storage::remove(host, format!("{HEAD}{project}"))
}
