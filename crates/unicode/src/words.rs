// The word boundary rules ported from unicode-segmentation 1.13.3, under the
// MIT license.

//! UAX #29 words.

use crate::props::Properties;

/// Word break classes, numbered as scripts/unidata numbers them.
#[derive(Clone, Copy, PartialEq)]
enum Category {
    ALetter,
    Any,
    Cr,
    DoubleQuote,
    Extend,
    ExtendNumLet,
    Format,
    HebrewLetter,
    Katakana,
    Lf,
    MidLetter,
    MidNum,
    MidNumLet,
    Newline,
    Numeric,
    RegionalIndicator,
    SingleQuote,
    WSegSpace,
    Zwj,
}

fn category(c: char) -> Category {
    use Category::*;
    const ALL: [Category; 19] = [
        ALetter,
        Any,
        Cr,
        DoubleQuote,
        Extend,
        ExtendNumLet,
        Format,
        HebrewLetter,
        Katakana,
        Lf,
        MidLetter,
        MidNum,
        MidNumLet,
        Newline,
        Numeric,
        RegionalIndicator,
        SingleQuote,
        WSegSpace,
        Zwj,
    ];
    ALL[Properties::of(c).word_category() as usize]
}

#[derive(Clone, Copy, PartialEq)]
enum State {
    Start,
    Letter,
    HLetter,
    Numeric,
    Katakana,
    ExtendNumLet,
    /// After one regional indicator.
    RegionalHalf,
    /// After a pair of them.
    RegionalFull,
    FormatExtend(Require),
    Zwj,
    Emoji,
    WSegSpace,
}

#[derive(Clone, Copy, PartialEq)]
enum Require {
    AcceptNone,
    Letter,
    HLetter,
    AcceptQLetter,
    Numeric,
}

fn next_category(s: &str, idx: usize) -> Option<Category> {
    let mut chars = s[idx..].chars();
    chars.next();
    chars.next().map(category)
}

/// The length of the first word-bounded segment of `s`, which isn't empty.
fn first_segment(s: &str) -> usize {
    use Category as C;

    let mut take_curr = true;
    let mut idx = 0;
    let mut saveidx = 0;
    let mut state = State::Start;
    let mut cat = C::Any;
    let mut skipped_format_extend = false;

    for (curr, ch) in s.char_indices() {
        idx = curr;

        // Whether or not the previous category was ZWJ, before it is updated.
        let prev_zwj = cat == C::Zwj;
        cat = category(ch);

        // Rule WB4: ignore Extend, Format and ZWJ everywhere but after CR, LF
        // and Newline, which have left the loop by now.
        if state != State::Start && matches!(cat, C::Extend | C::Format | C::Zwj) {
            skipped_format_extend = true;
            continue;
        }

        // Rule WB3c, which runs before rule WB4.
        if prev_zwj && Properties::of(ch).is_extended_pictographic() {
            state = State::Emoji;
            continue;
        }

        state = match state {
            State::Start if cat == C::Cr => {
                if next_category(s, idx) == Some(C::Lf) {
                    idx += 1; // rule WB3
                }
                break; // rule WB3a
            }
            State::Start => match cat {
                C::ALetter => State::Letter,
                C::HebrewLetter => State::HLetter,
                C::Numeric => State::Numeric,
                C::Katakana => State::Katakana,
                C::ExtendNumLet => State::ExtendNumLet,
                C::RegionalIndicator => State::RegionalHalf,
                C::Lf | C::Newline => break,
                C::Zwj => State::Zwj,
                C::WSegSpace => State::WSegSpace,
                _ => {
                    if let Some(C::Format | C::Extend | C::Zwj) = next_category(s, idx) {
                        state = State::FormatExtend(Require::AcceptNone);
                        continue;
                    }
                    break; // rule WB999
                }
            },
            State::WSegSpace if cat == C::WSegSpace && !skipped_format_extend => State::WSegSpace,
            State::Letter | State::HLetter => match cat {
                C::ALetter => State::Letter,
                C::HebrewLetter => State::HLetter,
                C::Numeric => State::Numeric,
                C::ExtendNumLet => State::ExtendNumLet,
                C::DoubleQuote if state == State::HLetter => {
                    saveidx = idx;
                    State::FormatExtend(Require::HLetter) // rule WB7b
                }
                C::SingleQuote if state == State::HLetter => {
                    State::FormatExtend(Require::AcceptQLetter) // rule WB7a
                }
                C::MidLetter | C::MidNumLet | C::SingleQuote => {
                    saveidx = idx;
                    State::FormatExtend(Require::Letter) // rule WB6
                }
                _ => {
                    take_curr = false;
                    break;
                }
            },
            State::Numeric => match cat {
                C::Numeric => State::Numeric,
                C::ALetter => State::Letter,
                C::HebrewLetter => State::HLetter,
                C::ExtendNumLet => State::ExtendNumLet,
                C::MidNum | C::MidNumLet | C::SingleQuote => {
                    saveidx = idx;
                    State::FormatExtend(Require::Numeric) // rule WB12
                }
                _ => {
                    take_curr = false;
                    break;
                }
            },
            State::Katakana if cat == C::Katakana => State::Katakana,
            State::Katakana if cat == C::ExtendNumLet => State::ExtendNumLet,
            State::ExtendNumLet => match cat {
                C::ExtendNumLet => State::ExtendNumLet,
                C::ALetter => State::Letter,
                C::HebrewLetter => State::HLetter,
                C::Numeric => State::Numeric,
                C::Katakana => State::Katakana,
                _ => {
                    take_curr = false;
                    break;
                }
            },
            State::RegionalHalf if cat == C::RegionalIndicator => State::RegionalFull,
            State::FormatExtend(require) => match require {
                Require::Numeric if cat == C::Numeric => State::Numeric,
                Require::Letter | Require::AcceptQLetter if cat == C::ALetter => State::Letter,
                Require::Letter | Require::AcceptQLetter if cat == C::HebrewLetter => {
                    State::HLetter
                }
                Require::HLetter if cat == C::HebrewLetter => State::HLetter,
                Require::AcceptNone | Require::AcceptQLetter => {
                    take_curr = false; // emit all the Format|Extend characters
                    break;
                }
                _ => break, // rewind, below
            },
            State::WSegSpace
            | State::Katakana
            | State::RegionalHalf
            | State::RegionalFull
            | State::Zwj
            | State::Emoji => {
                take_curr = false;
                break;
            }
        }
    }

    if let State::FormatExtend(Require::Letter | Require::HLetter | Require::Numeric) = state {
        idx = saveidx;
        take_curr = false;
    }

    if take_curr {
        idx + s[idx..].chars().next().map_or(0, char::len_utf8)
    } else {
        idx
    }
}

/// The end of the first word-bounded segment of an ASCII string.
fn first_ascii_segment(bytes: &[u8]) -> usize {
    fn is_core(b: u8) -> bool {
        b.is_ascii_alphanumeric() || b == b'_'
    }
    fn is_infix(b: u8, prev: u8, next: u8) -> bool {
        match b {
            b'.' | b',' | b';' | b'\'' if prev.is_ascii_digit() && next.is_ascii_digit() => true,
            b'\'' | b'.' | b':' if prev.is_ascii_alphabetic() && next.is_ascii_alphabetic() => true,
            _ => false,
        }
    }

    let len = bytes.len();
    let mut i = 1;
    if bytes[0] == b' ' {
        while i < len && bytes[i] == b' ' {
            i += 1;
        }
    } else if is_core(bytes[0]) {
        while i < len
            && (is_core(bytes[i])
                || (i + 1 < len && is_infix(bytes[i], bytes[i - 1], bytes[i + 1])))
        {
            i += 1;
        }
    } else if bytes[0] == b'\r' && len >= 2 && bytes[1] == b'\n' {
        i = 2;
    }
    i
}

/// Whether `s` has two or more words: segments with an alphanumeric character.
pub(crate) fn has_two_words(s: &str) -> bool {
    let ascii = s.is_ascii();
    let mut words = 0;
    let mut rest = s;
    while !rest.is_empty() {
        let end = if ascii {
            first_ascii_segment(rest.as_bytes())
        } else {
            first_segment(rest)
        };
        let (segment, tail) = rest.split_at(end);
        rest = tail;
        let is_word = if ascii {
            segment.bytes().any(|b| b.is_ascii_alphanumeric())
        } else {
            segment.chars().any(|c| Properties::of(c).is_alphanumeric())
        };
        if is_word {
            words += 1;
            if words == 2 {
                return true;
            }
        }
    }
    false
}
