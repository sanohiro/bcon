//! Index consecutive, equally spaced matches without expanding them for navigation.
use std::collections::VecDeque;
use std::ops::Range;

type Hit = (usize, usize, usize, usize);

#[derive(Debug)]
struct Run {
    index: usize,
    row: usize,
    last: usize,
    // Grid columns are bounded by u16::MAX, even across a resize.
    start: u16,
    end: u16,
    stride: u16,
}

impl Run {
    fn new(index: usize, (row, start, last, end): Hit, stride: u16) -> Self {
        debug_assert!(u16::try_from(start).is_ok() && u16::try_from(end).is_ok());
        Self {
            index,
            row,
            last,
            start: start as u16,
            end: end as u16,
            stride,
        }
    }

    fn at(&self, i: usize) -> Hit {
        let delta = (i - self.index) * usize::from(self.stride);
        (
            self.row,
            usize::from(self.start) + delta,
            self.last,
            usize::from(self.end) + delta,
        )
    }
}

#[derive(Default, Debug)]
pub struct SearchMatches {
    runs: VecDeque<Run>,
    // Absolute hit ordinal immediately past the last run. Evicting rows
    // never changes the ordinals of the remaining highlights.
    end: usize,
}

impl SearchMatches {
    fn start(&self) -> usize {
        self.runs.front().map_or(self.end, |r| r.index)
    }
    pub fn len(&self) -> usize {
        self.end - self.start()
    }
    pub fn is_empty(&self) -> bool {
        self.runs.is_empty()
    }

    pub(super) fn clear(&mut self) {
        // Reuse ordinary result buffers, but don't pin a large index
        // in a pane after editing or clearing a dense query.
        if self.runs.capacity() * std::mem::size_of::<Run>() > 1024 * 1024 {
            self.runs = VecDeque::new();
        } else {
            self.runs.clear();
        }
        self.end = 0;
    }

    pub(super) fn expire_before(&mut self, row: u64) -> usize {
        let before = self.start();
        while self.runs.front().is_some_and(|r| (r.row as u64) < row) {
            self.runs.pop_front();
        }
        self.start() - before
    }

    pub(super) fn truncate(&mut self, len: usize) {
        self.end = self.start() + len;
        self.runs
            .truncate(self.runs.partition_point(|r| r.index < self.end));
    }

    pub(super) fn push_back(&mut self, hit: Hit) {
        let (row, a, last, b) = hit;
        if let Some(run) = self.runs.back_mut() {
            let (r, x, s, y) = run.at(run.index);
            if row == last && row == r && r == s && a >= x && b >= y && a - x == b - y {
                if self.end == run.index + 1 {
                    run.stride = (a - x) as u16;
                }
                if run.at(self.end) == hit {
                    self.end += 1;
                    return;
                }
            }
        }
        self.runs.push_back(Run::new(self.end, hit, 0));
        self.end += 1;
    }

    pub(super) fn ascii_hits(&mut self, row: usize, bytes: &[u8], needle: u8) {
        let mut offset = 0;
        while let Some(i) = memchr::memchr(needle, &bytes[offset..]) {
            let a = offset + i;
            offset = a + 1;
            while bytes.get(offset) == Some(&needle) {
                offset += 1;
            }
            if offset == a + 1 {
                self.push_back((row, a, row, a + 1));
            } else {
                self.runs
                    .push_back(Run::new(self.end, (row, a, row, a + 1), 1));
                self.end += offset - a;
            }
        }
    }

    pub(super) fn get(&self, i: usize) -> Option<Hit> {
        if i >= self.len() {
            return None;
        }
        let n = self.start() + i;
        Some(self.runs[self.runs.partition_point(|r| r.index <= n) - 1].at(n))
    }

    pub(super) fn range(&self, range: Range<usize>) -> impl Iterator<Item = Hit> + '_ {
        let start = self.start();
        let mut run = self
            .runs
            .partition_point(|r| r.index < start + range.start)
            .saturating_sub(1);
        range.map(move |i| {
            let n = start + i;
            if self.runs.get(run + 1).is_some_and(|r| r.index <= n) {
                run += 1;
            }
            self.runs[run].at(n)
        })
    }

    pub(super) fn partition_point(&self, pred: impl Fn(&Hit) -> bool) -> usize {
        let next = self.runs.partition_point(|r| pred(&r.at(r.index)));
        if next == 0 {
            return 0;
        }
        let run = &self.runs[next - 1];
        let mut lo = run.index + 1;
        let mut hi = self.runs.get(next).map_or(self.end, |r| r.index);
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            if pred(&run.at(mid)) {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        lo - self.start()
    }

    #[cfg(test)]
    pub(super) fn allocated_bytes(&self) -> usize {
        self.runs.capacity() * std::mem::size_of::<Run>()
    }
}

#[cfg(test)]
impl<const N: usize> PartialEq<[Hit; N]> for SearchMatches {
    fn eq(&self, rhs: &[Hit; N]) -> bool {
        self.range(0..self.len()).eq(rhs.iter().copied())
    }
}

#[test]
fn indexed_hits_survive_partial_truncation_and_row_eviction() {
    let mut hits = SearchMatches::default();
    hits.ascii_hits(0, &[b'x'; 500], b'x');
    hits.ascii_hits(1, b"x x x xx", b'x');
    assert!(hits.allocated_bytes() < 1024);
    assert_eq!(hits.partition_point(|h| (h.0, h.1) < (0, 255)), 255);
    assert_eq!(hits.expire_before(1), 500);
    hits.truncate(4);
    assert_eq!(hits.get(2), Some((1, 4, 1, 5)));
    assert_eq!(
        hits,
        [(1, 0, 1, 1), (1, 2, 1, 3), (1, 4, 1, 5), (1, 6, 1, 7)]
    );
}

#[test]
fn clearing_dense_results_releases_the_large_index() {
    let mut matches = SearchMatches::default();
    let line = b"xx ".repeat(40);
    for row in 0..10_000 {
        matches.ascii_hits(row, &line, b'x');
    }
    assert_eq!(matches.len(), 800_000);
    assert!(matches.allocated_bytes() > 8 * 1024 * 1024);
    matches.clear();
    assert_eq!(matches.allocated_bytes(), 0);
    matches.push_back((1, 2, 1, 3));
    assert_eq!(matches.get(0), Some((1, 2, 1, 3)));
}
