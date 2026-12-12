//! Conservative control-region predicate over the decoder's successful token
//! walk. It gates repeated-row eligibility and table token text without following
//! jumps or calculating formulas; ordinary formula acceptance stays unchanged.
use super::MAX_STACK;

// Conservative native-conversion eligibility bounds, not ordinary decoder
// limits. The saved+converted sum also bounds transient u16 fixup endpoints.
const MAX_CONVERTED_BYTES: usize = 12_288;
const MAX_FIXUPS: usize = 6_144;

#[derive(Clone, Copy)]
pub(super) enum Kind<'a> {
    Ordinary,
    If(u16),
    Choose {
        count: u16,
        table: &'a [u8],
    },
    Skip(u16),
    Function {
        opcode: u8,
        id: u16,
        arguments: usize,
    },
}

pub(super) struct Token<'a> {
    pub start: usize,
    pub end: usize,
    pub before: usize,
    pub after: usize,
    pub consumed: usize,
    // Native token width when conversion changes it (strings and table arrays).
    // Auxiliary array values occupy a separate buffer, outside this length.
    pub converted_bytes: Option<usize>,
    pub kind: Kind<'a>,
}

#[derive(Clone, Copy)]
enum Region<'a> {
    If { first_skip: usize },
    Choose { table: &'a [u8], count: usize },
}

struct Frame<'a> {
    start: usize,
    depth: usize,
    branches: usize,
    terminal: Option<usize>,
    last_skip_end: Option<usize>,
    region: Region<'a>,
}

impl Frame<'_> {
    fn floor(&self) -> Option<usize> {
        self.depth.checked_add(self.branches)
    }

    fn next_skip(&self) -> Option<usize> {
        match self.region {
            Region::If { first_skip } => (self.branches == 0).then_some(first_skip),
            Region::Choose { table, count } if self.branches < count => {
                let index = self.branches.checked_add(1)?.checked_mul(2)?;
                let end = index.checked_add(2)?;
                let word = u16::from_le_bytes(table.get(index..end)?.try_into().ok()?);
                self.start.checked_add(usize::from(word))
            }
            Region::Choose { .. } => None,
        }
    }

    fn maximum_branches(&self) -> usize {
        match self.region {
            Region::If { .. } => 2,
            Region::Choose { count, .. } => count,
        }
    }

    fn terminal_matches(&self, kind: &Kind<'_>) -> bool {
        let Kind::Function {
            opcode,
            id,
            arguments,
        } = kind
        else {
            return false;
        };
        if !matches!(opcode, 0x22 | 0x42 | 0x62) || self.branches.checked_add(1) != Some(*arguments)
        {
            return false;
        }
        match self.region {
            Region::If { .. } => *id == 1 && (1..=2).contains(&self.branches),
            Region::Choose { count, .. } => *id == 100 && self.branches == count,
        }
    }
}

pub(super) struct Controls<'a> {
    saved_bytes: usize,
    next: usize,
    converted: usize,
    fixups: usize,
    seen: bool,
    frames: Vec<Frame<'a>>,
}

impl<'a> Controls<'a> {
    pub fn new(saved_bytes: usize) -> Self {
        Self {
            saved_bytes,
            next: 0,
            converted: 0,
            fixups: 0,
            seen: false,
            frames: Vec::new(),
        }
    }

    fn size_allowed(&self) -> bool {
        !self.seen
            || self.converted <= MAX_CONVERTED_BYTES
                && self
                    .saved_bytes
                    .checked_add(self.converted)
                    .is_some_and(|sum| sum <= usize::from(u16::MAX))
    }

    fn add_fixups(&mut self, count: usize) -> bool {
        let Some(total) = self.fixups.checked_add(count) else {
            return false;
        };
        self.fixups = total;
        total <= MAX_FIXUPS
    }

    // All open regions protect their still-pending boundaries, not only the
    // innermost region. A nested token/table must not swallow an outer target.
    fn pending_boundaries_allow(&self, token: &Token<'_>) -> bool {
        for (index, frame) in self.frames.iter().enumerate() {
            for (target, skip) in [(frame.next_skip(), true), (frame.terminal, false)] {
                let Some(target) = target else { continue };
                if token.start > target || token.start < target && token.end > target {
                    return false;
                }
                if token.start == target
                    && (index + 1 != self.frames.len()
                        || if skip {
                            !matches!(token.kind, Kind::Skip(_))
                        } else {
                            !frame.terminal_matches(&token.kind)
                        })
                {
                    return false;
                }
            }
        }
        true
    }

    pub fn observe(&mut self, token: Token<'a>) -> bool {
        if token.start != self.next || token.end <= token.start || token.end > self.saved_bytes {
            return false;
        }
        let converted_start = self.converted;
        let width = token
            .converted_bytes
            .or_else(|| token.end.checked_sub(token.start));
        let Some(converted) = width.and_then(|width| self.converted.checked_add(width)) else {
            return false;
        };
        self.next = token.end;
        self.converted = converted;
        if !self.pending_boundaries_allow(&token) {
            return false;
        }
        let closing = self
            .frames
            .last()
            .is_some_and(|frame| frame.terminal == Some(token.start));
        if closing {
            let frame = self.frames.last().unwrap();
            let parent_floor = if self.frames.len() > 1 {
                self.frames[self.frames.len() - 2].floor()
            } else {
                Some(0)
            };
            if !frame.terminal_matches(&token.kind)
                || token.end.checked_sub(token.start) != Some(4)
                || frame.last_skip_end != Some(token.start)
                || frame.floor() != Some(token.before)
                || frame.branches.checked_add(1) != Some(token.consumed)
                || token.after != frame.depth
                || !frame
                    .depth
                    .checked_sub(1)
                    .zip(parent_floor)
                    .is_some_and(|(prefix, floor)| prefix >= floor)
            {
                return false;
            }
            self.frames.pop();
            return self.size_allowed();
        }
        let floor = match self.frames.last() {
            Some(frame) => {
                if frame.branches >= frame.maximum_branches() {
                    return false;
                }
                frame.floor()
            }
            None => Some(0),
        };
        if !token
            .before
            .checked_sub(token.consumed)
            .zip(floor)
            .is_some_and(|(remaining, floor)| remaining >= floor)
        {
            return false;
        }
        match token.kind {
            Kind::If(data) => {
                let Some(target) = token.start.checked_add(usize::from(data)) else {
                    return false;
                };
                if token.end.checked_sub(token.start) != Some(4)
                    || target <= token.end
                    || target
                        .checked_add(4)
                        .is_none_or(|end| end >= self.saved_bytes)
                {
                    return false;
                }
                if !self.open(
                    &token,
                    converted_start,
                    Region::If { first_skip: target },
                    1,
                ) {
                    return false;
                }
            }
            Kind::Choose { count, table } => {
                let count = usize::from(count);
                if !(1..=29).contains(&count) {
                    return false;
                }
                let Some(table_bytes) = count.checked_add(1).and_then(|count| count.checked_mul(2))
                else {
                    return false;
                };
                if table.len() != table_bytes
                    || token.end.checked_sub(token.start) != table_bytes.checked_add(4)
                    || usize::from(u16::from_le_bytes([table[0], table[1]])) != table_bytes
                {
                    return false;
                }
                let mut previous = token.end;
                for word in table[2..].as_chunks::<2>().0 {
                    let Some(target) = token
                        .start
                        .checked_add(usize::from(u16::from_le_bytes([word[0], word[1]])))
                    else {
                        return false;
                    };
                    if target <= previous
                        || target
                            .checked_add(4)
                            .is_none_or(|end| end >= self.saved_bytes)
                    {
                        return false;
                    }
                    previous = target;
                }
                if !self.open(
                    &token,
                    converted_start,
                    Region::Choose { table, count },
                    count + 1,
                ) {
                    return false;
                }
            }
            Kind::Skip(data) => {
                if data < 3
                    || token.end.checked_sub(token.start) != Some(4)
                    || token.consumed != 0
                    || token.before != token.after
                    || converted_start
                        .checked_add(5)
                        .is_none_or(|base| base > usize::from(u16::MAX))
                {
                    return false;
                }
                let Some(target) = token
                    .start
                    .checked_add(1)
                    .and_then(|start| start.checked_add(usize::from(data)))
                else {
                    return false;
                };
                if target < token.end
                    || target
                        .checked_add(4)
                        .is_none_or(|end| end > self.saved_bytes)
                {
                    return false;
                }
                let Some(frame) = self.frames.last_mut() else {
                    return false;
                };
                if frame.floor().and_then(|floor| floor.checked_add(1)) != Some(token.before)
                    || frame.next_skip().is_some_and(|skip| skip != token.start)
                    || frame.terminal.is_some_and(|terminal| terminal != target)
                {
                    return false;
                }
                frame.terminal = Some(target);
                frame.last_skip_end = Some(token.end);
                let Some(branches) = frame.branches.checked_add(1) else {
                    return false;
                };
                frame.branches = branches;
                if !self.add_fixups(1) {
                    return false;
                }
            }
            Kind::Ordinary | Kind::Function { .. } => {}
        }
        self.size_allowed()
    }

    fn open(
        &mut self,
        token: &Token<'_>,
        converted_start: usize,
        region: Region<'a>,
        fixups: usize,
    ) -> bool {
        let floor = self.frames.last().map_or(Some(0), Frame::floor);
        if self.frames.len() >= MAX_STACK
            || token.consumed != 0
            || token.before != token.after
            || floor.is_none_or(|floor| token.before <= floor)
            || converted_start
                .checked_add(4)
                .is_none_or(|base| base > usize::from(u16::MAX))
            || !self.add_fixups(fixups)
        {
            return false;
        }
        self.seen = true;
        self.frames.push(Frame {
            start: token.start,
            depth: token.before,
            branches: 0,
            terminal: None,
            last_skip_end: None,
            region,
        });
        true
    }

    pub fn finish(&self) -> bool {
        self.next == self.saved_bytes && self.frames.is_empty() && self.size_allowed()
    }
}

#[cfg(test)]
mod tests;
