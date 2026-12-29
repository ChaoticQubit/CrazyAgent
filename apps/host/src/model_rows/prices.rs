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
    let plain = undated(model.split(['@', '[']).next().unwrap_or(model));
    table().get(plain).or_else(|| variant_rates(plain))
}

/// The name without a closing `-` and eight digits.
fn undated(name: &str) -> &str {
    let date = |tail: &str| tail.len() == 8 && tail.bytes().all(|byte| byte.is_ascii_digit());
    name.rsplit_once('-')
        .filter(|(_, tail)| date(tail))
        .map_or(name, |(head, _)| head)
}

/// The rates of the longest listed name this one extends after a `-`, unless what follows
/// starts with a version of one or two digits.
fn variant_rates(name: &str) -> Option<&'static Rates> {
    let (rest, base) = name.rmatch_indices('-').find_map(|(at, _)| {
        let base = table().get(&name[..at])?;
        Some((&name[at + 1..], base))
    })?;
    let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
    let closed = matches!(rest.as_bytes().get(digits), None | Some(b'-' | b'.'));
    let later_version = closed && (1..=2).contains(&digits);
    (!later_version).then_some(base)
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
