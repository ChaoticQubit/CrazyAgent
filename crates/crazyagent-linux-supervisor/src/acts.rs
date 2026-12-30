#![forbid(unsafe_code)]

use crate::filter::Call;
use crate::rules::Target;

/// Whom a call of [`crate::filter::STEERING`] changes, read from its registers as the kernel reads
/// them. Inputs: the call and its arguments. Output: the process, group or user it names, or none
/// for the caller itself, a call that only reads and one the kernel refuses by itself.
pub fn steered(call: Call, args: [u64; 6]) -> Option<Target> {
    let [first, second, third, ..] = args;
    let one = |id: u64| Some(id as i32).filter(|id| *id != 0).map(Target::One);
    let kind = match call {
        Call::Prlimit64 if third == 0 => return None,
        Call::Prlimit64
        | Call::SchedSetaffinity
        | Call::SchedSetscheduler
        | Call::SchedSetparam
        | Call::SchedSetattr => return one(first),
        Call::Setpriority => first as u32,
        Call::IoprioSet => (first as u32).wrapping_sub(1),
        _ => return None,
    };
    match (kind, second as i32) {
        (0, _) => one(second),
        (1, 0) => Some(Target::OwnGroup),
        (1, group) => Some(Target::Group(group)),
        (2, _) => Some(Target::Everyone),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_steering_call_names_one_process_a_group_or_everyone() {
        let of = |call, first: i64, second: i64, third: u64| {
            steered(call, [first as u64, second as u64, third, 0, 0, 0])
        };
        assert_eq!(of(Call::Prlimit64, 42, 7, 1), Some(Target::One(42)));
        assert_eq!(of(Call::Prlimit64, 42, 7, 1 << 32), Some(Target::One(42)));
        assert_eq!(of(Call::Prlimit64, 42, 7, 0), None, "it only reads");
        assert_eq!(of(Call::Prlimit64, 0, 7, 1), None);
        for call in [
            Call::SchedSetaffinity,
            Call::SchedSetscheduler,
            Call::SchedSetparam,
            Call::SchedSetattr,
        ] {
            assert_eq!(of(call, 42, 0, 0), Some(Target::One(42)), "{call:?}");
            assert_eq!(of(call, -42, 0, 0), Some(Target::One(-42)), "{call:?}");
            assert_eq!(of(call, 0, 0, 0), None, "{call:?}");
        }
        for (call, first) in [(Call::Setpriority, 0), (Call::IoprioSet, 1)] {
            assert_eq!(of(call, first, 0, 5), None, "{call:?}");
            assert_eq!(of(call, first, 42, 5), Some(Target::One(42)));
            assert_eq!(of(call, first + 1, 0, 5), Some(Target::OwnGroup));
            assert_eq!(of(call, first + 1, 42, 5), Some(Target::Group(42)));
            assert_eq!(of(call, first + 2, 0, 5), Some(Target::Everyone));
            assert_eq!(of(call, first + 2, 1000, 5), Some(Target::Everyone));
            assert_eq!(of(call, first + 3, 42, 5), None, "the kernel refuses it");
        }
        assert_eq!(of(Call::Kill, 42, 0, 0), None);
    }
}
