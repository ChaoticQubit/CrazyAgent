use crate::rules::Node;

/// The nodes of a folder and of each folder above it, nearest first. The root is known by being the
/// folder above itself, so it is asked for once more after it was reached. Inputs: the folder's
/// node, the most folders it may lie below the root and what gives the next folder up at each call.
/// Output: the chain, none for a folder that lies deeper, or the error of a step.
pub(crate) fn chain<E>(
    folder: Node,
    most: usize,
    mut above: impl FnMut() -> Result<Node, E>,
) -> Result<Option<Vec<Node>>, E> {
    let mut chain = vec![folder];
    loop {
        let node = above()?;
        if chain.last() == Some(&node) {
            return Ok(Some(chain));
        }
        if chain.len() > most {
            return Ok(None);
        }
        chain.push(node);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Climbs from a folder so many folders below the root, whose node is 0. Output: the chain and
    /// how often the next folder was asked for.
    fn climbed(depth: u64, most: usize) -> (Option<Vec<Node>>, u64) {
        let mut asked = 0;
        let chain = chain((1, depth), most, || {
            asked += 1;
            Ok::<_, ()>((1, depth.saturating_sub(asked)))
        });
        (chain.unwrap(), asked)
    }

    #[test]
    fn a_folder_at_the_bound_leads_up_to_the_root_and_one_deeper_is_refused() {
        for most in [0, 1, 3, 2048] {
            let depth = most as u64;
            let whole: Vec<Node> = (0..=depth).rev().map(|node| (1, node)).collect();
            assert_eq!(climbed(depth, most), (Some(whole), depth + 1));
            assert_eq!(climbed(depth + 1, most).0, None);
        }
        assert_eq!(climbed(0, 3), (Some(vec![(1, 0)]), 1));
    }

    #[test]
    fn a_step_that_fails_ends_the_climb() {
        let mut steps = [Ok((1, 1)), Err("gone")].into_iter();
        assert_eq!(chain((1, 2), 8, || steps.next().unwrap()), Err("gone"));
    }
}
