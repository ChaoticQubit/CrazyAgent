function sameMap(left, right) {
  const names = Object.keys(left);
  return names.length === Object.keys(right).length
    && names.every((name) => Object.hasOwn(right, name) && left[name] === right[name]);
}

const sameData = (left, right) => (left ?? null) === (right ?? null) || JSON.stringify(left) === JSON.stringify(right);

function alike(left, right) {
  return left === right || (
    left.tag === right.tag && left.cls === right.cls
    && (left.ns ?? null) === (right.ns ?? null)
    && left.text === right.text && left.on === right.on
    && (left.value ?? null) === (right.value ?? null)
    && sameData(left.arg, right.arg)
    && sameMap(left.attrs, right.attrs) && sameMap(left.style, right.style)
    && left.kids.length === right.kids.length
    && left.kids.every((kid, at) => same(kid, right.kids[at]))
  );
}

/** Whether two view nodes draw the same and are named the same among their siblings, all the
 * way down. Inputs: the two nodes. Output: a boolean. */
export function same(left, right) {
  return left === right || (left.key === right.key && alike(left, right));
}

/** For each new sibling the place of the old one it follows, or -1 for one to build. Equal
 * siblings at both ends pair first, then equal keys. A loose node may then follow one as loose
 * that is left between the same two neighbours.
 * Inputs: the old and the new nodes. Output: from, the places, and how many at the head and the
 * tail are equal as they are. */
export function pair(olds, news) {
  const from = new Array(news.length).fill(-1);
  const most = Math.min(olds.length, news.length);
  let head = 0;
  while (head < most && alike(olds[head], news[head])) {
    from[head] = head;
    head += 1;
  }
  let tail = 0;
  while (tail < most - head && alike(olds.at(-1 - tail), news.at(-1 - tail))) {
    tail += 1;
    from[news.length - tail] = olds.length - tail;
  }
  const [oldEnd, newEnd] = [olds.length - tail, news.length - tail];
  if (head === oldEnd || head === newEnd) return { from, head, tail };
  const named = new Map();
  for (let at = head; at < oldEnd; at += 1) named.set(olds[at].key, at);
  const taken = new Set();
  for (let at = head; at < newEnd; at += 1) {
    from[at] = named.get(news[at].key) ?? -1;
    taken.add(from[at]);
  }
  const spare = new Map();
  const gap = (start) => {
    spare.clear();
    for (let at = start; at < oldEnd && !taken.has(at); at += 1) {
      const kind = olds[at].loose ?? null;
      if (kind === null) continue;
      if (spare.has(kind)) spare.get(kind).places.push(at);
      else spare.set(kind, { places: [at], next: 0 });
    }
  };
  gap(head);
  for (let at = head; at < newEnd; at += 1) {
    if (from[at] >= 0) gap(from[at] + 1);
    else if (news[at].loose) {
      const left = spare.get(news[at].loose);
      if (left !== undefined && left.next < left.places.length) {
        from[at] = left.places[left.next];
        left.next += 1;
      }
    }
  }
  return { from, head, tail };
}

/** Which siblings can stay where they are while the others move around them: the most that
 * already stand in order. Input: the old place of each, or -1. Output: a boolean for each. */
export function still(from) {
  const ends = [];
  const before = new Array(from.length).fill(-1);
  from.forEach((place, at) => {
    if (place < 0) return;
    let low = ends.length;
    if (low > 0 && from[ends[low - 1]] > place) {
      let high = low;
      low = 0;
      while (low < high) {
        const middle = (low + high) >> 1;
        if (from[ends[middle]] < place) low = middle + 1;
        else high = middle;
      }
    }
    if (low > 0) before[at] = ends[low - 1];
    ends[low] = at;
  });
  const stays = new Array(from.length).fill(false);
  for (let at = ends.at(-1) ?? -1; at >= 0; at = before[at]) stays[at] = true;
  return stays;
}
