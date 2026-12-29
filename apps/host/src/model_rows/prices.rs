use std::collections::BTreeMap;
use std::sync::OnceLock;

use serde::Deserialize;

/// The bundled price snapshot: picodollars per token for each model.
const BUNDLED: &str = include_str!("prices.json");

#[derive(Deserialize)]
struct Snapshot {
    models: BTreeMap<String, Rates>,
}

#[derive(Deserialize)]
struct Rates {
    input: u64,
    output: u64,
    cache_write: Option<u64>,
    cache_read: Option<u64>,
    tier: Option<Tier>,
}

/// The rates of a prompt longer than the threshold.
#[derive(Deserialize)]
struct Tier {
    threshold: u64,
    input: u64,
    output: u64,
    cache_write: Option<u64>,
    cache_read: Option<u64>,
}

fn table() -> &'static BTreeMap<String, Rates> {
    static TABLE: OnceLock<BTreeMap<String, Rates>> = OnceLock::new();
    TABLE.get_or_init(|| {
        serde_json::from_str::<Snapshot>(BUNDLED)
            .expect("the bundled price snapshot is valid")
            .models
    })
}

/// The rates of a model: its own name without a date, else the longest listed name it
/// extends with something other than a later version.
fn rates(model: &str) -> Option<&'static Rates> {
    let name = model.split(['@', '[']).next().unwrap_or(model);
    let name = match name.rsplit_once('-') {
        Some((head, date)) if date.len() == 8 && date.bytes().all(|byte| byte.is_ascii_digit()) => {
            head
        }
        _ => name,
    };
    if let Some(found) = table().get(name) {
        return Some(found);
    }
    let (rest, found) = table()
        .iter()
        .filter_map(|(key, found)| {
            let rest = name.strip_prefix(key.as_str())?.strip_prefix('-')?;
            Some((rest, found))
        })
        .min_by_key(|(rest, _)| rest.len())?;
    let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
    let version = (1..=2).contains(&digits)
        && matches!(rest.as_bytes().get(digits), None | Some(b'-' | b'.'));
    (!version).then_some(found)
}

/// The tokens of one call: fresh input, output, cache reads and cache writes.
pub(super) type Tokens = [u64; 4];

/// The nanodollars of one call. Inputs: the model, the tokens of the
/// whole prompt, which choose the tier, and the call's tokens. Output: the cost, 0 for a
/// model the snapshot does not list.
pub(super) fn cost_nanos(model: &str, prompt: u64, tokens: Tokens) -> u64 {
    let Some(rates) = rates(model) else {
        return 0;
    };
    let tier = rates.tier.as_ref().filter(|tier| prompt > tier.threshold);
    let input = tier.map_or(rates.input, |tier| tier.input);
    let output = tier.map_or(rates.output, |tier| tier.output);
    let read = tier
        .and_then(|tier| tier.cache_read)
        .or(rates.cache_read)
        .unwrap_or(rates.input / 10);
    let write = tier
        .and_then(|tier| tier.cache_write)
        .or(rates.cache_write)
        .unwrap_or(input);
    let pico: u128 = tokens
        .iter()
        .zip([input, output, read, write])
        .map(|(count, rate)| u128::from(*count) * u128::from(rate))
        .sum();
    u64::try_from(pico / 1000).unwrap_or(u64::MAX)
}

/// What the cache writes a Claude model keeps for one hour cost above the five minute rate
/// [`cost_nanos`] charges every write, in nanodollars: they cost 1.6 times it. Inputs: the
/// model, the tokens of the whole prompt and the one hour writes.
pub(super) fn one_hour_nanos(model: &str, prompt: u64, one_hour: u64) -> u64 {
    let written = cost_nanos(model, prompt, [0, 0, 0, one_hour]);
    written / 5 * 3
}

#[cfg(test)]
mod tests;
