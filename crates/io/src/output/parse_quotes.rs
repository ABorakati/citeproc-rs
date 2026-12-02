use crate::output::micro_html::MicroNode;
use crate::IngestOptions;
use crate::LocalizedQuotes;
use crate::String;
#[cfg(test)]
use pretty_assertions::assert_eq;

pub fn parse_quotes(mut original: Vec<MicroNode>, options: &IngestOptions) -> Vec<MicroNode> {
    let matcher = QuoteMatcher {
        original: &original,
        options: &options,
    };
    let inters: Vec<_> = matcher.intermediates().collect();
    stamp(inters.len(), inters.into_iter(), &mut original, options)
}

impl LocalizedQuotes {
    fn force(kind: SFQuoteKind, punctuation_in_quote: bool) -> Self {
        let only_one = match kind {
            SFQuoteKind::SingleOpen | SFQuoteKind::SingleClose => {
                ("\u{2018}".into(), "\u{2019}".into())
            }
            SFQuoteKind::DoubleOpen | SFQuoteKind::DoubleClose => {
                ("\u{201C}".into(), "\u{201D}".into())
            }
            SFQuoteKind::FrenchClose | SFQuoteKind::FrenchOpen => {
                ("\u{ab}".into(), "\u{bb}".into())
            }
        };
        LocalizedQuotes {
            outer: only_one.clone(),
            inner: only_one,
            punctuation_in_quote,
        }
    }
}

/// For `flipflop_LeadingMarkupWithApostrophe.txt`
fn override_if_external(
    options: &IngestOptions,
    kind: SFQuoteKind,
    shape: Shape,
) -> LocalizedQuotes {
    if !options.is_external || shape == Shape::Straight {
        options.quotes.clone()
    } else {
        LocalizedQuotes::force(kind, options.quotes.punctuation_in_quote)
    }
}

#[test]
fn test_parse_quotes() {
    use crate::output::FormatCmd;
    assert_eq!(
        parse_quotes(
            vec![MicroNode::Text("'hello'".into())],
            &IngestOptions::default_with_quotes(LocalizedQuotes::simple())
        ),
        vec![MicroNode::Quoted {
            is_inner: false,
            localized: LocalizedQuotes::simple(),
            children: vec![MicroNode::Text("hello".into()),]
        }]
    );
    let options = Default::default();
    assert_eq!(
        parse_quotes(
            MicroNode::parse("<i>'quotes in italics'</i>", &options),
            &options
        ),
        vec![MicroNode::Formatted(
            vec![MicroNode::Quoted {
                is_inner: false,
                localized: LocalizedQuotes::simple(),
                children: vec![MicroNode::Text("quotes in italics".into()),]
            }],
            FormatCmd::FontStyleItalic
        )]
    );
}

#[test]
fn test_parse_external() {
    let mut options = IngestOptions::default();
    options.is_external = true;
    assert_eq!(
        parse_quotes(
            vec![MicroNode::Text("Hello'a, \u{2018}hello\u{2019}".into())],
            &options
        ),
        vec![
            MicroNode::Text("Hello\u{2019}a, ".into()),
            MicroNode::Quoted {
                is_inner: false,
                localized: LocalizedQuotes::force(SFQuoteKind::SingleClose, false),
                children: vec![MicroNode::Text("hello".into()),]
            }
        ]
    );
    assert_eq!(
        parse_quotes(
            vec![MicroNode::Text("Hello'a, \u{201c}hello\u{201d}".into())],
            &options
        ),
        vec![
            MicroNode::Text("Hello\u{2019}a, ".into()),
            MicroNode::Quoted {
                is_inner: false,
                localized: LocalizedQuotes::force(SFQuoteKind::DoubleClose, false),
                children: vec![MicroNode::Text("hello".into()),]
            }
        ]
    );
}

#[derive(Debug)]
enum Intermediate {
    Event(EventOwned),
    Index(usize),
}

#[derive(Debug)]
struct QuotedStack {
    dest: Vec<MicroNode>,
    stack: Vec<(SFQuoteKind, Shape, Vec<MicroNode>)>,
}
impl QuotedStack {
    fn with_capacity(n: usize) -> Self {
        QuotedStack {
            dest: Vec::with_capacity(n),
            stack: Vec::new(),
        }
    }
    fn mut_ref(&mut self) -> &mut Vec<MicroNode> {
        if let Some((_kind, _shape, top)) = self.stack.last_mut() {
            top
        } else {
            &mut self.dest
        }
    }
    fn push(&mut self, node: MicroNode) {
        self.mut_ref().push(node)
    }
    fn push_str(&mut self, txt: &str) {
        let dest = self.mut_ref();
        if let Some(MicroNode::Text(ref mut string)) = dest.last_mut() {
            string.push_str(txt);
        } else {
            dest.push(MicroNode::Text(txt.into()));
        }
    }
    fn push_string(&mut self, txt: String) {
        let dest = self.mut_ref();
        if let Some(MicroNode::Text(ref mut string)) = dest.last_mut() {
            string.push_str(&txt);
        } else {
            dest.push(MicroNode::Text(txt))
        }
    }
    fn collapse_hanging(mut self, quotes: &LocalizedQuotes) -> Vec<MicroNode> {
        while let Some((kind, shape, quoted)) = self.stack.pop() {
            self.push_str(kind.unmatched_str(shape, quotes));
            for node in quoted {
                match node {
                    MicroNode::Text(txt) => self.push_string(txt),
                    _ => self.push(node),
                }
            }
        }
        self.dest
    }
}

fn stamp<'a>(
    len_hint: usize,
    intermediates: impl Iterator<Item = Intermediate>,
    orig: &mut Vec<MicroNode>,
    options: &IngestOptions,
) -> Vec<MicroNode> {
    let mut stack = QuotedStack::with_capacity(len_hint);
    let mut drained = 0;
    let drain = |start: usize,
                 end: usize,
                 drained: &mut usize,
                 orig: &mut Vec<MicroNode>,
                 stack: &mut QuotedStack| {
        stack
            .mut_ref()
            .extend(orig.drain(start - *drained..end - *drained));
        *drained += end - start;
    };
    let mut range_wip: Option<(usize, usize)> = None;
    for inter in intermediates {
        // NEXT: turn this into a struct so you can get mutable reference to dest without
        // having it hanging around in target, and don't need this if statement replicated
        // everywhere.
        match inter {
            Intermediate::Event(ev) => {
                if let Some(range) = range_wip {
                    drain(range.0, range.1, &mut drained, orig, &mut stack);
                    range_wip = None;
                }
                match ev {
                    EventOwned::Text(txt) => stack.push_string(txt),
                    EventOwned::SmartMidwordInvertedComma(_) => stack.push_str("\u{2019}"),
                    EventOwned::SmartQuoteSingleOpen(shape) => {
                        stack
                            .stack
                            .push((SFQuoteKind::SingleOpen, shape, Vec::new()));
                    }
                    EventOwned::SmartQuoteDoubleOpen(shape) => {
                        stack
                            .stack
                            .push((SFQuoteKind::DoubleOpen, shape, Vec::new()));
                    }
                    EventOwned::SmartQuoteSingleClose(shape) => {
                        if let Some((SFQuoteKind::SingleOpen, _, _)) = stack.stack.last() {
                            let (_, _, children) = stack.stack.pop().unwrap();
                            stack.push(MicroNode::Quoted {
                                is_inner: false,
                                localized: override_if_external(
                                    options,
                                    SFQuoteKind::SingleClose,
                                    shape,
                                ),
                                children,
                            });
                        } else {
                            stack.push_str(
                                SFQuoteKind::SingleClose.unmatched_str(shape, &options.quotes),
                            );
                        }
                    }
                    EventOwned::SmartQuoteDoubleClose(shape) => {
                        if let Some((SFQuoteKind::DoubleOpen, _, _)) = stack.stack.last() {
                            let (_, _, children) = stack.stack.pop().unwrap();
                            stack.push(MicroNode::Quoted {
                                is_inner: false,
                                localized: override_if_external(
                                    options,
                                    SFQuoteKind::DoubleClose,
                                    shape,
                                ),
                                children,
                            });
                        } else {
                            stack.push_str(
                                SFQuoteKind::DoubleClose.unmatched_str(shape, &options.quotes),
                            );
                        }
                    }
                    EventOwned::SmartQuoteFrenchOpen => {
                        stack
                            .stack
                            .push((SFQuoteKind::FrenchOpen, Shape::Curly, Vec::new()));
                    }
                    EventOwned::SmartQuoteFrenchClose => {
                        if let Some((SFQuoteKind::FrenchOpen, _, _)) = stack.stack.last() {
                            let (_, _, children) = stack.stack.pop().unwrap();
                            stack.push(MicroNode::Quoted {
                                // The french locale uses guillemets as the outer quotes, so we'll
                                // do the same.
                                is_inner: false,
                                localized: override_if_external(
                                    options,
                                    SFQuoteKind::FrenchClose,
                                    Shape::Curly,
                                ),
                                children,
                            });
                        } else {
                            stack.push_str(
                                SFQuoteKind::FrenchClose
                                    .unmatched_str(Shape::Curly, &options.quotes),
                            );
                        }
                    }
                }
            }
            // Move sequential index references out of the array together where possible
            Intermediate::Index(ix) => {
                let node = orig.get_mut(ix - drained).unwrap();
                match node {
                    MicroNode::Quoted { children, .. }
                    | MicroNode::NoDecor(children)
                    | MicroNode::NoCase(children)
                    | MicroNode::Formatted(children, _) => {
                        let to_parse_owned = mem::replace(children, Vec::new());
                        let parsed = parse_quotes(to_parse_owned, options);
                        *children = parsed;
                    }
                    _ => {}
                };
                if let Some(ref mut range) = range_wip {
                    if range.1 == ix {
                        range.1 = ix + 1;
                    } else {
                        drain(range.0, range.1, &mut drained, orig, &mut stack);
                        range_wip = Some((ix, ix + 1));
                    }
                } else {
                    range_wip = Some((ix, ix + 1));
                }
            }
        }
    }
    if let Some(ref mut range) = range_wip {
        drain(range.0, range.1, &mut drained, orig, &mut stack);
    }
    stack.collapse_hanging(&options.quotes)
}

#[test]
fn test_stamp() {
    // env_logger::init();
    let mut orig = vec![MicroNode::Text("hi".into()), MicroNode::Text("ho".into())];
    let options = IngestOptions::default_with_quotes(LocalizedQuotes::simple());
    let inters = vec![
        Intermediate::Event(EventOwned::Text("prefix, ".into())),
        Intermediate::Event(EventOwned::SmartQuoteSingleOpen(Shape::Straight)),
        Intermediate::Index(0),
        Intermediate::Index(1),
        Intermediate::Event(EventOwned::Text("suffix".into())),
    ];
    assert_eq!(
        &stamp(2, inters.into_iter(), &mut orig, &options),
        &[MicroNode::Text("prefix, 'hihosuffix".into()),]
    );
    let mut orig = vec![MicroNode::Text("hi".into()), MicroNode::Text("ho".into())];
    let inters = vec![
        Intermediate::Event(EventOwned::Text("prefix, ".into())),
        Intermediate::Event(EventOwned::SmartQuoteSingleOpen(Shape::Straight)),
        Intermediate::Index(0),
        Intermediate::Index(1),
        Intermediate::Event(EventOwned::SmartQuoteSingleClose(Shape::Straight)),
        Intermediate::Event(EventOwned::Text(", suffix".into())),
    ];
    assert_eq!(
        &stamp(2, inters.into_iter(), &mut orig, &options),
        &[
            MicroNode::Text("prefix, ".into()),
            MicroNode::Quoted {
                localized: LocalizedQuotes::simple(),
                is_inner: false,
                children: vec![MicroNode::Text("hi".into()), MicroNode::Text("ho".into()),]
            },
            MicroNode::Text(", suffix".into()),
        ]
    );
}

#[derive(Debug)]
struct QuoteMatcher<'a> {
    original: &'a Vec<MicroNode>,
    options: &'a IngestOptions,
}

/// Find x in `[a, x]`, `[a, [b, [c, x]]]`, etc
fn leaning_text(node: &MicroNode, rightmost: bool) -> Option<&str> {
    match node {
        MicroNode::Quoted { ref children, .. }
        | MicroNode::NoDecor(ref children)
        | MicroNode::NoCase(ref children)
        | MicroNode::Formatted(ref children, _) => if rightmost {
            children.last()
        } else {
            children.first()
        }
        .and_then(|n| leaning_text(n, rightmost)),
        MicroNode::Text(text) => Some(text.as_str()),
    }
}

#[derive(Debug)]
enum EachSplitter<'a, I: Iterator<Item = Event<'a>> + 'a> {
    Index(Option<usize>),
    Splitter {
        splitter: I,
        seen_any: Option<bool>,
        index: usize,
    },
}

impl<'a, I: Iterator<Item = Event<'a>>> Iterator for EachSplitter<'a, I> {
    type Item = Intermediate;
    fn next(&mut self) -> Option<Self::Item> {
        match self {
            EachSplitter::Index(ref mut opt_ix) => {
                mem::replace(opt_ix, None).map(Intermediate::Index)
            }
            EachSplitter::Splitter {
                index,
                ref mut splitter,
                ref mut seen_any,
            } => {
                let nxt = splitter
                    .next()
                    .map(|ev| Intermediate::Event(ev.into()))
                    .or_else(|| {
                        mem::replace(seen_any, None).and_then(|any| {
                            if any {
                                None
                            } else {
                                Some(Intermediate::Index(*index))
                            }
                        })
                    });
                if nxt.is_some() {
                    *seen_any = Some(true);
                }
                nxt
            }
        }
    }
}

impl<'a> QuoteMatcher<'a> {
    fn intermediates(&'a self) -> impl Iterator<Item = Intermediate> + 'a {
        self.original
            .iter()
            .enumerate()
            .flat_map(move |(ix, node)| match node {
                MicroNode::Quoted { .. }
                | MicroNode::NoDecor(_)
                | MicroNode::NoCase(_)
                | MicroNode::Formatted(..) => EachSplitter::Index(Some(ix)),
                MicroNode::Text(ref string) => {
                    let prev = self
                        .original
                        .get(ix.wrapping_sub(1))
                        .and_then(|n| leaning_text(n, true));
                    let next = self
                        .original
                        .get(ix + 1)
                        .and_then(|n| leaning_text(n, false));
                    let splitter =
                        new_quote_splitter(&string, prev, next, french_terms(self.options))
                            .events();
                    EachSplitter::Splitter {
                        index: ix,
                        splitter,
                        seen_any: Some(false),
                    }
                }
            })
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum Shape {
    Straight,
    Curly,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum Event<'a> {
    Text(&'a str),
    SmartMidwordInvertedComma(Shape),
    SmartQuoteSingleOpen(Shape),
    SmartQuoteDoubleOpen(Shape),
    SmartQuoteSingleClose(Shape),
    SmartQuoteDoubleClose(Shape),
    SmartQuoteFrenchOpen,
    SmartQuoteFrenchClose,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum EventOwned {
    Text(String),
    SmartMidwordInvertedComma(Shape),
    SmartQuoteSingleOpen(Shape),
    SmartQuoteDoubleOpen(Shape),
    SmartQuoteSingleClose(Shape),
    SmartQuoteDoubleClose(Shape),
    SmartQuoteFrenchOpen,
    SmartQuoteFrenchClose,
}

impl<'a> From<Event<'a>> for EventOwned {
    fn from(ev: Event<'a>) -> Self {
        match ev {
            Event::Text(s) => EventOwned::Text(s.into()),
            Event::SmartMidwordInvertedComma(c) => EventOwned::SmartMidwordInvertedComma(c),
            Event::SmartQuoteSingleOpen(c) => EventOwned::SmartQuoteSingleOpen(c),
            Event::SmartQuoteDoubleOpen(c) => EventOwned::SmartQuoteDoubleOpen(c),
            Event::SmartQuoteSingleClose(c) => EventOwned::SmartQuoteSingleClose(c),
            Event::SmartQuoteDoubleClose(c) => EventOwned::SmartQuoteDoubleClose(c),
            Event::SmartQuoteFrenchOpen => EventOwned::SmartQuoteFrenchOpen,
            Event::SmartQuoteFrenchClose => EventOwned::SmartQuoteFrenchClose,
        }
    }
}

fn quote_event<'a>(ch: (SmartQuoteKind, char)) -> Option<Event<'a>> {
    let ev = match ch {
        (SmartQuoteKind::OpenSingleCurly, _) => Event::SmartQuoteSingleOpen(Shape::Curly),
        (SmartQuoteKind::CloseSingleCurly, _) => Event::SmartQuoteSingleClose(Shape::Curly),
        (SmartQuoteKind::OpenDoubleCurly, _) => Event::SmartQuoteDoubleOpen(Shape::Curly),
        (SmartQuoteKind::CloseDoubleCurly, _) => Event::SmartQuoteDoubleClose(Shape::Curly),
        (SmartQuoteKind::Open, '\'') => Event::SmartQuoteSingleOpen(Shape::Straight),
        (SmartQuoteKind::Close, '\'') => Event::SmartQuoteSingleClose(Shape::Straight),
        (SmartQuoteKind::Open, '"') => Event::SmartQuoteDoubleOpen(Shape::Straight),
        (SmartQuoteKind::Close, '"') => Event::SmartQuoteDoubleClose(Shape::Straight),
        (SmartQuoteKind::Midword, '\'') => Event::SmartMidwordInvertedComma(Shape::Straight),
        (SmartQuoteKind::Midword, '\u{2019}') => Event::SmartMidwordInvertedComma(Shape::Curly),
        // Don't parse this as a quote at all
        _ => {
            debug!("quote_event doesn't want a quote: {:?}", ch);
            return None;
        }
    };
    Some(ev)
}
use std::mem;
#[derive(Debug)]
struct Thingo<'a> {
    quote_event: Option<Event<'a>>,
    upto: Option<Event<'a>>,
    post: Option<Option<Event<'a>>>,
}

impl<'a> Iterator for Thingo<'a> {
    type Item = Event<'a>;
    fn next(&mut self) -> Option<Self::Item> {
        if let Some(ref mut post) = self.post {
            return mem::replace(post, None);
        }
        if self.quote_event.is_none() {
            return None;
        }
        mem::replace(&mut self.upto, None).or_else(|| mem::replace(&mut self.quote_event, None))
    }
}

impl<'a, I: Iterator<Item = SplitPoint>> Iterator for QuoteSplitter<'a, I> {
    type Item = Thingo<'a>;
    fn next(&mut self) -> Option<Self::Item> {
        if let Some((ix, quote_char)) = self.possibles.next() {
            let mut prefix = &self.string[..ix];
            let mut suffix = &self.string[ix + quote_char.len_utf8()..];
            if prefix.is_empty() {
                if let Some(prev) = self.previous_text_node {
                    prefix = prev;
                }
            }
            if suffix.is_empty() {
                if let Some(next) = self.subsequent_text_node {
                    suffix = next;
                }
            }
            let mut upto = &self.string[self.text_start..ix];
            let quote_event = if matches!(quote_char, FRENCH_OPEN | FRENCH_CLOSE) {
                // citeproc-js (`CSL.Util.FlipFlopper`, citeproc_commonjs.js:21287-21304)
                // only knows the guillemets as quote tags when they are the locale's own
                // open-quote / close-quote terms, and it matches the whole term, spaces
                // included. Anywhere else they are plain text.
                self.french_term_event(quote_char, ix, &mut upto)
            } else {
                quote_kind(quote_char, prefix, suffix)
                    .and_then(|kind| quote_event((kind, quote_char)))
            };
            if quote_event.is_some() && !matches!(quote_char, FRENCH_OPEN | FRENCH_CLOSE) {
                self.text_start = ix + quote_char.len_utf8();
            }
            Some(Thingo {
                quote_event,
                upto: Some(Event::Text(upto)),
                post: None,
            })
        } else if !self.emitted_last && self.text_start > 0 {
            // the remainder, after the last quote char
            self.emitted_last = true;
            Some(Thingo {
                quote_event: None,
                upto: None,
                post: Some(Some(Event::Text(&self.string[self.text_start..]))),
            })
        } else {
            None
        }
    }
}

fn quote_is_possible(ch: char) -> bool {
    match ch {
        '\'' | '"' | SINGLE_OPEN | SINGLE_CLOSE | DOUBLE_OPEN | DOUBLE_CLOSE | FRENCH_OPEN
        | FRENCH_CLOSE => true,
        _ => false,
    }
}

/// The locale's outer quote terms when they are guillemets (e.g. fr-FR: `«` NBSP, NBSP `»`).
fn french_terms(options: &IngestOptions) -> Option<(&str, &str)> {
    let (open, close) = (options.quotes.outer.0.as_ref(), options.quotes.outer.1.as_ref());
    (open.starts_with(FRENCH_OPEN) && close.ends_with(FRENCH_CLOSE)).then_some((open, close))
}

type SplitPoint = (usize, char);

#[derive(Debug)]
struct QuoteSplitter<'a, I: Iterator<Item = SplitPoint> + 'a> {
    string: &'a str,
    previous_text_node: Option<&'a str>,
    subsequent_text_node: Option<&'a str>,
    text_start: usize,
    possibles: I,
    emitted_last: bool,
    /// The locale's outer `(open-quote, close-quote)` terms, when they are guillemets.
    french_terms: Option<(&'a str, &'a str)>,
}

impl<'a, I: Iterator<Item = SplitPoint>> QuoteSplitter<'a, I> {
    /// Matches the locale's guillemet term around `ix`, moving `text_start` past it and
    /// ending `upto` where the term begins.
    fn french_term_event(
        &mut self,
        quote_char: char,
        ix: usize,
        upto: &mut &'a str,
    ) -> Option<Event<'a>> {
        let (open, close) = self.french_terms?;
        let after = ix + quote_char.len_utf8();
        if quote_char == FRENCH_OPEN {
            if !self.string[ix..].starts_with(open) {
                return None;
            }
            self.text_start = ix + open.len();
            Some(Event::SmartQuoteFrenchOpen)
        } else {
            let term_start = after.checked_sub(close.len())?;
            if term_start < self.text_start || !self.string[..after].ends_with(close) {
                return None;
            }
            *upto = &self.string[self.text_start..term_start];
            self.text_start = after;
            Some(Event::SmartQuoteFrenchClose)
        }
    }
}


fn new_quote_splitter<'a>(
    string: &'a str,
    prev: Option<&'a str>,
    next: Option<&'a str>,
    french_terms: Option<(&'a str, &'a str)>,
) -> QuoteSplitter<'a, impl Iterator<Item = SplitPoint> + 'a> {
    QuoteSplitter {
        string,
        previous_text_node: prev,
        subsequent_text_node: next,
        text_start: 0,
        possibles: string
            .char_indices()
            .filter(|&(_, ch)| quote_is_possible(ch)),
        emitted_last: false,
        french_terms,
    }
}

impl<'a, I: Iterator<Item = SplitPoint>> QuoteSplitter<'a, I> {
    fn events(self) -> impl Iterator<Item = Event<'a>> {
        self.flat_map(|x: Thingo| x).filter(|ev| match ev {
            Event::Text("") => false,
            _ => true,
        })
    }
}

#[test]
fn test_quote_splitter_simple() {
    let string = "hello, I'm a man with a plan, \"Canal Panama\".";
    let splitter = new_quote_splitter(string, None, None, None);
    let mut events = Vec::new();
    for event in splitter.events() {
        events.push(event);
    }
    assert_eq!(
        events,
        vec![
            Event::Text("hello, I"),
            Event::SmartMidwordInvertedComma(Shape::Straight),
            Event::Text("m a man with a plan, "),
            Event::SmartQuoteDoubleOpen(Shape::Straight),
            Event::Text("Canal Panama"),
            Event::SmartQuoteDoubleClose(Shape::Straight),
            Event::Text("."),
        ]
    );
    let string = "hello, I'm a man with a plan, \u{201c}Canal Panama\u{201d}.";
    let splitter = new_quote_splitter(string, None, None, None);
    let mut events = Vec::new();
    for event in splitter.events() {
        events.push(event);
    }
    assert_eq!(
        events,
        vec![
            Event::Text("hello, I"),
            Event::SmartMidwordInvertedComma(Shape::Straight),
            Event::Text("m a man with a plan, "),
            Event::SmartQuoteDoubleOpen(Shape::Curly),
            Event::Text("Canal Panama"),
            Event::SmartQuoteDoubleClose(Shape::Curly),
            Event::Text("."),
        ]
    );
}

#[test]
fn test_quote_splitter_french() {
    let string = "hello, I'm a man with a plan, \u{ab}Canal Panama\u{bb}.";
    let splitter = new_quote_splitter(string, None, None, Some(("\u{ab}", "\u{bb}")));
    let mut events = Vec::new();
    for event in splitter.events() {
        events.push(event);
    }
    assert_eq!(
        events,
        vec![
            Event::Text("hello, I"),
            Event::SmartMidwordInvertedComma(Shape::Straight),
            Event::Text("m a man with a plan, "),
            Event::SmartQuoteFrenchOpen,
            Event::Text("Canal Panama"),
            Event::SmartQuoteFrenchClose,
            Event::Text("."),
        ]
    );
}

#[test]
fn test_quote_splitter_french_matches_the_whole_locale_term() {
    // fr-FR: open-quote is `«` + NBSP and close-quote is NBSP + `»`.
    let terms = Some(("\u{ab}\u{a0}", "\u{a0}\u{bb}"));
    let events = |string| {
        new_quote_splitter(string, None, None, terms)
            .events()
            .collect::<Vec<_>>()
    };
    assert_eq!(
        events("a \u{ab}\u{a0}Canal Panama\u{a0}\u{bb}."),
        vec![
            Event::Text("a "),
            Event::SmartQuoteFrenchOpen,
            Event::Text("Canal Panama"),
            Event::SmartQuoteFrenchClose,
            Event::Text("."),
        ]
    );
    // Guillemets with any other spacing are not the locale's terms: plain text, so no event.
    for plain in [
        "a \u{ab}Canal Panama\u{bb}.",
        "a \u{ab} Canal Panama \u{bb}.",
        "a \u{ab}\u{202f}Canal Panama\u{202f}\u{bb}.",
    ] {
        assert_eq!(events(plain), Vec::<Event>::new());
    }
}

#[test]
fn test_quote_splitter_french_needs_guillemet_locale() {
    let string = "a \u{ab}\u{a0}Canal Panama\u{a0}\u{bb}.";
    let events: Vec<_> = new_quote_splitter(string, None, None, None)
        .events()
        .collect();
    assert_eq!(events, Vec::<Event>::new());
}

#[derive(Debug, Copy, Clone, PartialEq)]
enum SmartQuoteKind {
    Open,
    Close,
    Midword,
    OpenSingleCurly,
    OpenDoubleCurly,
    CloseSingleCurly,
    CloseDoubleCurly,
}

impl SmartQuoteKind {
    fn from_curly(ch: char) -> Option<Self> {
        if ch == SINGLE_OPEN {
            Some(SmartQuoteKind::OpenSingleCurly)
        } else if ch == SINGLE_CLOSE {
            Some(SmartQuoteKind::CloseSingleCurly)
        } else if ch == DOUBLE_OPEN {
            Some(SmartQuoteKind::OpenDoubleCurly)
        } else if ch == DOUBLE_CLOSE {
            Some(SmartQuoteKind::CloseDoubleCurly)
        } else {
            None
        }
    }
}

use super::puncttable::is_punctuation;

/// Determines what kind a smart quote should open at this point
fn quote_kind(character: char, prefix: &str, suffix: &str) -> Option<SmartQuoteKind> {
    let not_italic_ish = |c: &char| *c != '*' && *c != '~' && *c != '_' && *c != '\'' && *c != '"';

    // Beginning and end of line == whitespace.
    let next_char = suffix.chars().filter(not_italic_ish).nth(0);
    let prev_char = prefix.chars().rev().filter(not_italic_ish).nth(0);

    let next_white = next_char.map(|x| x.is_whitespace());
    let prev_white = prev_char.map(|x| x.is_whitespace());
    let next_char = next_char.unwrap_or(' ');
    let prev_char = prev_char.unwrap_or(' ');
    // i.e. braces and the like
    let not_term_punc = |c: char| is_punctuation(c) && c != '.' && c != ',';
    let wordy = |c: char| !is_punctuation(c) && !c.is_whitespace() && !c.is_control();

    let curly = SmartQuoteKind::from_curly(character);
    if let Some(curly) = curly {
        if let SmartQuoteKind::CloseSingleCurly = curly {
            if wordy(prev_char) && wordy(next_char) {
                return Some(SmartQuoteKind::Midword);
            }
        }
        return Some(curly);
    } else if prev_white.unwrap_or(false) && next_white.unwrap_or(false) {
        // l ' eau glaceé shouldn't cause an open or close, it's just weird.
        Some(SmartQuoteKind::Midword)
    } else if prev_white.unwrap_or(true) && next_char.is_numeric() && character == '\'' {
        // '09 -- force a close quote
        Some(SmartQuoteKind::Midword)
    } else if !prev_white.unwrap_or(true) && next_white.unwrap_or(true) {
        Some(SmartQuoteKind::Close)
    } else if prev_white.unwrap_or(true) && !next_white.unwrap_or(true) {
        Some(SmartQuoteKind::Open)
    } else if next_white.unwrap_or(true)
        && (prev_char == '.' || prev_char == ',' || prev_char == '!')
    {
        Some(SmartQuoteKind::Close)
    } else if is_punctuation(prev_char) && not_term_punc(next_char) {
        Some(SmartQuoteKind::Close)
    } else if not_term_punc(prev_char) && is_punctuation(next_char) {
        Some(SmartQuoteKind::Open)
    } else if wordy(prev_char) && wordy(next_char) && character == '\'' {
        Some(SmartQuoteKind::Midword)
    } else if is_punctuation(prev_char) && wordy(next_char) {
        Some(SmartQuoteKind::Open)
    } else if wordy(prev_char) && is_punctuation(next_char) {
        Some(SmartQuoteKind::Close)
    } else {
        None
    }
}

#[derive(Debug)]
enum SFQuoteKind {
    SingleOpen,
    SingleClose,
    DoubleOpen,
    DoubleClose,
    FrenchOpen,
    FrenchClose,
    // no midword
}

impl SFQuoteKind {
    fn unmatched_str<'q>(&self, shape: Shape, quotes: &'q LocalizedQuotes) -> &'q str {
        match (self, shape) {
            (SFQuoteKind::SingleOpen, Shape::Straight) => "'",
            (SFQuoteKind::SingleOpen, Shape::Curly) => "\u{2018}",
            // The United Nations' decision -> curly.
            (SFQuoteKind::SingleClose, _) => "\u{2019}",
            (SFQuoteKind::DoubleOpen, Shape::Straight) => "\"",
            (SFQuoteKind::DoubleOpen, Shape::Curly) => "\u{201c}",
            (SFQuoteKind::DoubleClose, Shape::Straight) => "\"",
            (SFQuoteKind::DoubleClose, Shape::Curly) => "\u{201d}",
            // citeproc-js neutralizes a stray tag back into its own text: the whole
            // locale term (citeproc_commonjs.js:21695-21705).
            (SFQuoteKind::FrenchOpen, _) => quotes.outer.0.as_ref(),
            (SFQuoteKind::FrenchClose, _) => quotes.outer.1.as_ref(),
        }
    }
}

const SINGLE_OPEN: char = '\u{2018}';
const SINGLE_CLOSE: char = '\u{2019}';
const DOUBLE_OPEN: char = '\u{201c}';
const DOUBLE_CLOSE: char = '\u{201d}';
const FRENCH_OPEN: char = '\u{ab}';
const FRENCH_CLOSE: char = '\u{bb}';

// const fn make_first_byte_lut(chars: &[char]) -> [bool; 256] {
//     let mut lut = [bool; 256];
//     let mut scratch = [u8; 4];
//     for c in chars {
//         let bs = c.encode_utf8(&mut scratcb)
//         lut[bs[0]] = true;
//     }
//     lut
// }
