//! A list's part of the refreshes a submission makes in front of its steps
//! ([`super::refresh_front`]), folded while the list is recorded.
//!
//! The submission went over every step of every list it sends to find them
//! (tens of thousands of refreshes a frame, on the thread the frame waits
//! for), once more after recording had already seen each of them go by. Now
//! each list keeps, per copy, the span its refreshes cover before its shaders
//! first write that copy, and whether they do ([`FrontAcc`]); the submission
//! joins those, list after list ([`Join`]), into what `front_spans` (its
//! reference, in the tests) gives for all their steps. A list whose steps were not all recorded in
//! order (refreshes put in among them afterwards, `HostList::take_coming`)
//! is gone over step by step, as before.

use super::{ByCopy, Touch};

/// What one list's steps are to `front_spans`: per copy (by
/// address), in the order the list first names each.
#[derive(Default)]
pub(super) struct FrontAcc {
    at: ByCopy<usize>,
    /// Copy, and from, to of its refreshes before the list first gave it to
    /// shaders (`usize::MAX, 0`: none), and whether the list did.
    copies: Vec<(usize, usize, usize, bool)>,
    /// The places among the list's steps of its texture steps, in order.
    textures: Vec<usize>,
    /// Steps were put in among those folded: the fold may not say what the
    /// steps do in their order.
    broken: bool,
}

impl FrontAcc {
    fn copy(&mut self, copy: usize) -> &mut (usize, usize, usize, bool) {
        let copies = &mut self.copies;
        let i = *self.at.entry(copy).or_insert_with(|| {
            copies.push((copy, usize::MAX, 0, false));
            copies.len() - 1
        });
        &mut self.copies[i]
    }

    /// The list refreshes `[from, to)` of `copy`.
    pub(super) fn on_refresh(&mut self, copy: usize, from: usize, to: usize) {
        let c = self.copy(copy);
        // (After the list's own shaders write it: around what they write.)
        if !c.3 {
            (c.1, c.2) = (c.1.min(from), c.2.max(to));
        }
    }

    /// The list gives `copy` to shaders that write it.
    pub(super) fn on_gpu_write(&mut self, copy: usize) {
        self.copy(copy).3 = true;
    }

    /// The list's step at `at` brings a texture's staging up to date.
    pub(super) fn on_texture(&mut self, at: usize) {
        self.textures.push(at);
    }

    /// Steps were put in among the list's own.
    pub(super) fn on_put_in(&mut self) {
        self.broken = true;
    }

    /// Whether the fold says what the list's steps do (else they are gone
    /// over).
    pub(super) fn whole(&self) -> bool {
        !self.broken
    }

    /// The places of the list's texture steps (with [`FrontAcc::whole`]).
    pub(super) fn textures(&self) -> &[usize] {
        &self.textures
    }
}

/// A submission's lists' folds joined in their order: `front_spans` of all
/// their steps.
pub(super) struct Join {
    at: ByCopy<usize>,
    /// (Copy, from, to), in the order they come, and the part that gave it to
    /// shaders last.
    spans: Vec<(usize, usize, usize)>,
    given: Vec<u32>,
    part: u32,
}

impl Default for Join {
    fn default() -> Self {
        Join {
            at: ByCopy::default(),
            spans: Vec::new(),
            given: Vec::new(),
            // (As `front_spans`: 0 is "never given".)
            part: 1,
        }
    }
}

impl Join {
    fn copy(&mut self, copy: usize) -> usize {
        let (spans, given) = (&mut self.spans, &mut self.given);
        *self.at.entry(copy).or_insert_with(|| {
            spans.push((copy, usize::MAX, 0));
            given.push(0);
            spans.len() - 1
        })
    }

    /// Another part of the submission begins.
    pub(super) fn part(&mut self) {
        self.part += 1;
    }

    /// The next list, by its fold: what it refreshes of a copy before its
    /// shaders write it is in front, unless a list before it in the same
    /// part gave that copy to shaders.
    pub(super) fn list(&mut self, front: &FrontAcc) {
        for &(copy, from, to, wrote) in &front.copies {
            let i = self.copy(copy);
            if self.given[i] != self.part {
                let span = &mut self.spans[i];
                (span.1, span.2) = (span.1.min(from), span.2.max(to));
            }
            if wrote {
                self.given[i] = self.part;
            }
        }
    }

    /// The next step of a list gone over step by step.
    pub(super) fn touch(&mut self, touch: Touch) {
        match touch {
            Touch::Refresh(copy, from, to) => {
                let i = self.copy(copy);
                if self.given[i] != self.part {
                    let span = &mut self.spans[i];
                    (span.1, span.2) = (span.1.min(from), span.2.max(to));
                }
            }
            Touch::Write(copy) => {
                let i = self.copy(copy);
                self.given[i] = self.part;
            }
            Touch::Part => self.part(),
            Touch::Nothing => {}
        }
    }

    /// Per copy what is refreshed in front, as `front_spans` gives it.
    pub(super) fn spans(mut self) -> Vec<(usize, usize, usize)> {
        self.spans.retain(|s| s.1 < s.2);
        self.spans
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Touch, front_spans};
    use super::{FrontAcc, Join};

    /// One step of a made-up list.
    #[derive(Clone, Copy, Debug)]
    enum Made {
        Refresh(usize, usize, usize),
        Write(usize),
        Other,
    }

    fn touch(step: Made) -> Touch {
        match step {
            Made::Refresh(copy, from, to) => Touch::Refresh(copy, from, to),
            Made::Write(copy) => Touch::Write(copy),
            Made::Other => Touch::Nothing,
        }
    }

    fn fold(steps: &[Made]) -> FrontAcc {
        let mut front = FrontAcc::default();
        for (at, &step) in steps.iter().enumerate() {
            match step {
                Made::Refresh(copy, from, to) => front.on_refresh(copy, from, to),
                Made::Write(copy) => front.on_gpu_write(copy),
                Made::Other => front.on_texture(at),
            }
        }
        front
    }

    /// `lists` joined by their folds (each list in `scanned` gone over step
    /// by step instead), a new part at each list `parts` names, and the same
    /// gone over whole by `front_spans`.
    fn both(lists: &[Vec<Made>], parts: &[usize], scanned: &[usize]) -> (Vec<(usize, usize, usize)>, Vec<(usize, usize, usize)>) {
        let mut join = Join::default();
        let mut touches = Vec::new();
        for (n, steps) in lists.iter().enumerate() {
            if parts.contains(&n) {
                join.part();
                touches.push(Touch::Part);
            }
            if scanned.contains(&n) {
                steps.iter().for_each(|&s| join.touch(touch(s)));
            } else {
                join.list(&fold(steps));
            }
            touches.extend(steps.iter().map(|&s| touch(s)));
        }
        (join.spans(), front_spans(touches.into_iter()))
    }

    /// The case of `front_spans`' own test, cut into lists: the same spans.
    #[test]
    fn lists_folded_apart_and_joined_give_the_submissions_spans() {
        use Made::{Other, Refresh, Write};
        let lists = vec![
            vec![Refresh(1, 10, 20), Refresh(1, 12, 25)],
            vec![Refresh(2, 0, 5), Other, Write(1), Refresh(1, 0, 100)],
            vec![Write(3), Refresh(3, 1, 2), Refresh(4, 7, 9)],
            vec![Refresh(1, 30, 40), Write(4), Refresh(4, 0, 9)],
        ];
        let (joined, whole) = both(&lists, &[3], &[]);
        assert_eq!(joined, [(1, 10, 40), (2, 0, 5), (4, 7, 9)]);
        assert_eq!(joined, whole);
        // A list gone over step by step among folded ones: the same.
        let (joined, _) = both(&lists, &[3], &[1]);
        assert_eq!(joined, whole);
    }

    /// A copy written by an earlier list of the same part keeps a later
    /// list's refreshes out of the front; in the next part they are in.
    #[test]
    fn a_write_holds_for_the_rest_of_its_part() {
        use Made::{Refresh, Write};
        let lists = vec![vec![Write(7)], vec![Refresh(7, 0, 10)], vec![Refresh(7, 50, 60)]];
        let (joined, whole) = both(&lists, &[], &[]);
        assert!(joined.is_empty());
        assert_eq!(joined, whole);
        let (joined, whole) = both(&lists, &[2], &[]);
        assert_eq!(joined, [(7, 50, 60)]);
        assert_eq!(joined, whole);
    }

    /// Made-up submissions of many lists, refreshes and writes of a few
    /// copies, parts here and there, some lists gone over step by step: the
    /// folds joined give what `front_spans` gives, in the same order.
    #[test]
    fn folds_joined_match_the_steps_gone_over() {
        // (xorshift: the same lists every run.)
        let mut state = 0x9e37_79b9_7f4a_7c15u64;
        let mut next = |n: u64| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state % n) as usize
        };
        for _ in 0..2000 {
            let lists: Vec<Vec<Made>> = (0..1 + next(6))
                .map(|_| {
                    (0..next(12))
                        .map(|_| match next(10) {
                            0..=5 => {
                                let from = next(1000);
                                Made::Refresh(next(5), from, from + 1 + next(200))
                            }
                            6..=7 => Made::Write(next(5)),
                            _ => Made::Other,
                        })
                        .collect()
                })
                .collect();
            let parts: Vec<usize> = (0..lists.len()).filter(|_| next(3) == 0).collect();
            let scanned: Vec<usize> = (0..lists.len()).filter(|_| next(4) == 0).collect();
            let (joined, whole) = both(&lists, &parts, &scanned);
            assert_eq!(joined, whole, "{lists:?}, parts {parts:?}, gone over {scanned:?}");
        }
    }

    /// A fold knows its texture steps by place, and that steps put in among
    /// its own break it.
    #[test]
    fn a_fold_keeps_its_textures_and_knows_when_it_is_broken() {
        let mut front = fold(&[Made::Other, Made::Refresh(1, 0, 4), Made::Other]);
        assert_eq!(front.textures(), &[0, 2]);
        assert!(front.whole());
        front.on_put_in();
        assert!(!front.whole());
    }
}
