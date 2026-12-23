// Ported from ICU4X `icu_collections::char16trie`, under the Unicode License v3.

//! Stepping through the contraction and prefix tries of the collation data.

const MAX_BRANCH_LINEAR_SUB_NODE_LENGTH: usize = 5;
const MIN_LINEAR_MATCH: u16 = 0x30;
const MAX_LINEAR_MATCH_LENGTH: u16 = 0x10;
const MIN_VALUE_LEAD: u16 = MIN_LINEAR_MATCH + MAX_LINEAR_MATCH_LENGTH; // 0x40
const NODE_TYPE_MASK: u16 = MIN_VALUE_LEAD - 1; // 0x003f
const VALUE_IS_FINAL: u16 = 0x8000;
const MAX_ONE_UNIT_VALUE: u16 = 0x3fff;
const MIN_TWO_UNIT_VALUE_LEAD: u16 = MAX_ONE_UNIT_VALUE + 1; // 0x4000
const MAX_ONE_UNIT_NODE_VALUE: u16 = 0xff;
const MIN_TWO_UNIT_NODE_VALUE_LEAD: u16 = MIN_VALUE_LEAD + ((MAX_ONE_UNIT_NODE_VALUE + 1) << 6); // 0x4040
const THREE_UNIT_NODE_VALUE_LEAD: u16 = 0x7fc0;
const THREE_UNIT_VALUE_LEAD: u16 = 0x7fff;
const MAX_ONE_UNIT_DELTA: u16 = 0xfbff;
const MIN_TWO_UNIT_DELTA_LEAD: u16 = MAX_ONE_UNIT_DELTA + 1; // 0xfc00
const THREE_UNIT_DELTA_LEAD: u16 = 0xffff;

fn skip_value_at(pos: usize, lead: u16) -> usize {
    if lead < MIN_TWO_UNIT_VALUE_LEAD {
        pos
    } else if lead < THREE_UNIT_VALUE_LEAD {
        pos + 1
    } else {
        pos + 2
    }
}

fn skip_node_value(pos: usize, lead: u16) -> usize {
    if lead < MIN_TWO_UNIT_NODE_VALUE_LEAD {
        pos
    } else if lead < THREE_UNIT_NODE_VALUE_LEAD {
        pos + 1
    } else {
        pos + 2
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Char16TrieCursor {
    trie: &'static [u16],
    pos: Option<usize>,
    remaining_match_length: Option<u8>,
}

impl Char16TrieCursor {
    #[inline]
    pub fn new(trie: &'static [u16]) -> Self {
        Self {
            trie,
            pos: Some(0),
            remaining_match_length: None,
        }
    }

    #[inline]
    fn unit(&self, pos: usize) -> Option<u16> {
        self.trie.get(pos).copied()
    }

    #[inline]
    pub fn step(&mut self, c: char) {
        let c = c as u32;
        if c <= 0xFFFF {
            self.step16(c as u16);
        } else {
            self.step16(((c >> 10) + 0xd7c0) as u16);
            self.step16(((c & 0x3ff) | 0xdc00) as u16);
        }
    }

    fn step16(&mut self, c: u16) {
        let Some(pos) = self.pos else {
            return;
        };
        self.pos = if let Some(length) = self.remaining_match_length {
            if Some(c) == self.unit(pos) {
                self.remaining_match_length = length.checked_sub(1);
                Some(pos + 1)
            } else {
                None
            }
        } else {
            self.next_impl(pos, c)
        };
    }

    pub fn value(&self) -> Option<i32> {
        if self.remaining_match_length.is_some() {
            return None;
        }
        let pos = self.pos?;
        let lead_unit = self.unit(pos)?;
        if lead_unit < MIN_VALUE_LEAD {
            None
        } else if lead_unit & VALUE_IS_FINAL != 0 {
            Some(self.read_value(pos + 1, lead_unit & 0x7fff).unwrap_or(0))
        } else {
            Some(self.read_node_value(pos + 1, lead_unit).unwrap_or(0))
        }
    }

    pub fn is_empty(&self) -> bool {
        let Some(pos) = self.pos else {
            return true;
        };
        self.remaining_match_length.is_none()
            && match self.unit(pos) {
                Some(u) => u & VALUE_IS_FINAL != 0,
                None => true,
            }
    }

    fn branch_next(&self, mut pos: usize, mut length: usize, in_unit: u16) -> Option<usize> {
        if length == 0 {
            length = self.unit(pos)? as usize;
            pos += 1;
        }
        length += 1;
        while length > MAX_BRANCH_LINEAR_SUB_NODE_LENGTH {
            if in_unit < self.unit(pos)? {
                length >>= 1;
                pos = self.jump_by_delta(pos + 1)?;
            } else {
                length = length - (length >> 1);
                pos = self.skip_delta(pos + 1)?;
            }
        }
        loop {
            if in_unit == self.unit(pos)? {
                pos += 1;
                let node = self.unit(pos)?;
                if node & VALUE_IS_FINAL != 0 {
                    return Some(pos);
                }
                pos += 1;
                if node < MIN_TWO_UNIT_VALUE_LEAD {
                    pos += node as usize;
                } else if node < THREE_UNIT_VALUE_LEAD {
                    pos += (((node - MIN_TWO_UNIT_VALUE_LEAD) as u32) << 16) as usize
                        | self.unit(pos)? as usize;
                    pos += 1;
                } else {
                    pos += ((self.unit(pos)? as usize) << 16) | self.unit(pos + 1)? as usize;
                    pos += 2;
                }
                return Some(pos);
            }
            length -= 1;
            pos = self.skip_value(pos + 1)?;
            if length <= 1 {
                break;
            }
        }
        if in_unit == self.unit(pos)? {
            Some(pos + 1)
        } else {
            None
        }
    }

    fn next_impl(&mut self, pos: usize, in_unit: u16) -> Option<usize> {
        let mut node = self.unit(pos)?;
        let mut pos = pos + 1;
        loop {
            if node < MIN_LINEAR_MATCH {
                return self.branch_next(pos, node as usize, in_unit);
            } else if node < MIN_VALUE_LEAD {
                let length = (node - MIN_LINEAR_MATCH) as u8;
                if in_unit == self.unit(pos)? {
                    self.remaining_match_length = length.checked_sub(1);
                    return Some(pos + 1);
                }
                break;
            } else if (node & VALUE_IS_FINAL) != 0 {
                break;
            } else {
                pos = skip_node_value(pos, node);
                node &= NODE_TYPE_MASK;
            }
        }
        None
    }

    fn jump_by_delta(&self, pos: usize) -> Option<usize> {
        let delta = self.unit(pos)?;
        let v = if delta < MIN_TWO_UNIT_DELTA_LEAD {
            pos + 1 + delta as usize
        } else if delta == THREE_UNIT_DELTA_LEAD {
            let delta = ((self.unit(pos + 1)? as usize) << 16) | (self.unit(pos + 2)? as usize);
            pos + delta + 3
        } else {
            let delta = (((delta - MIN_TWO_UNIT_DELTA_LEAD) as usize) << 16)
                | (self.unit(pos + 1)? as usize);
            pos + delta + 2
        };
        Some(v)
    }

    fn skip_value(&self, pos: usize) -> Option<usize> {
        let lead_unit = self.unit(pos)?;
        Some(skip_value_at(pos + 1, lead_unit & 0x7fff))
    }

    fn skip_delta(&self, pos: usize) -> Option<usize> {
        let delta = self.unit(pos)?;
        let v = if delta < MIN_TWO_UNIT_DELTA_LEAD {
            pos + 1
        } else if delta == THREE_UNIT_DELTA_LEAD {
            pos + 3
        } else {
            pos + 2
        };
        Some(v)
    }

    fn read_value(&self, pos: usize, lead_unit: u16) -> Option<i32> {
        let v = if lead_unit < MIN_TWO_UNIT_VALUE_LEAD {
            lead_unit as i32
        } else if lead_unit < THREE_UNIT_VALUE_LEAD {
            (((lead_unit - MIN_TWO_UNIT_VALUE_LEAD) as i32) << 16) | self.unit(pos)? as i32
        } else {
            ((self.unit(pos)? as i32) << 16) | self.unit(pos + 1)? as i32
        };
        Some(v)
    }

    fn read_node_value(&self, pos: usize, lead_unit: u16) -> Option<i32> {
        let v = if lead_unit < MIN_TWO_UNIT_NODE_VALUE_LEAD {
            ((lead_unit >> 6) - 1) as i32
        } else if lead_unit < THREE_UNIT_NODE_VALUE_LEAD {
            ((((lead_unit & 0x7fc0) - MIN_TWO_UNIT_NODE_VALUE_LEAD) as i32) << 10)
                | self.unit(pos)? as i32
        } else {
            ((self.unit(pos)? as i32) << 16) | self.unit(pos + 1)? as i32
        };
        Some(v)
    }
}
