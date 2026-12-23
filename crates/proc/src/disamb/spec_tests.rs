//! Machine check of the CSL 1.0.2 "Expansion of Individual Names" ladder and the
//! `givenname-disambiguation-rule` table against `SingleNameDisambIter` +
//! `DisambNameData::apply_upto_pass`, exhaustively over
//! rule (5) x primary (2) x form (2) x initialize-with (2) x initialize (2) = 80 name elements,
//! plus the year-suffix letter sequence over 1..=20000.
//!
//! Registered from `names.rs` (`#[cfg(test)] mod spec_tests;`) so it can reach crate-private items.
//! Executable model + SMT proofs: `scripts/formal_csl_disambiguation.py`.
//!
//! Spec text (specification.rst, "Disambiguation"):
//!  * "1. If `initialize-with` is set and `initialize` has its default value of "true", then:
//!    (a) Initials can be shown by rendering the name with a `form` value of "long" instead of
//!    "short" ... (b) Full given names can be shown instead of initials by rendering the name
//!    with `initialize` set to "false" ... 2. If `initialize-with` is *not* set, full given names
//!    can be shown by rendering the name with a `form` value of "long" instead of "short""
//!  * "all-names-with-initials: As "all-names", but name expansion is limited to showing initials
//!    (see step 1(a) above). No disambiguation attempt is made when `initialize-with` is not set
//!    or when `initialize` is set to "false"."
//!  * "primary-name: As "all-names", but disambiguation is limited to the first name of each cite."

use super::SingleNameDisambIter;
use super::*;
use crate::test::MockProcessor;
use citeproc_io::PersonName;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Lvl {
    Short,
    Initials,
    Full,
}

fn style_and_fmt() -> (Style, Markup, &'static str) {
    let mut db = MockProcessor::new();
    db.set_style_text(
        r#"<?xml version="1.0" encoding="utf-8"?>
<style class="in-text" version="1.0"><citation><layout><text value="x"/></layout></citation></style>"#,
    );
    let nps = crate::names::name_part_space(&db.default_lang());
    ((*db.style()).clone(), db.get_formatter(), nps)
}

fn person() -> PersonName {
    PersonName {
        family: Some("Doe".into()),
        given: Some("John Paul".into()),
        ..Default::default()
    }
}

fn render(style: &Style, fmt: &Markup, nps: &'static str, el: &NameEl, primary: bool) -> EdgeData {
    DisambNameData {
        ref_id: Atom::from("r"),
        var: NameVariable::Author,
        el: el.clone(),
        value: person(),
        primary,
        all_same_family_name: false,
    }
    .single_name_edge_with(style, fmt, nps, Formatting::default(), false)
}

/// The spec ladder for a name element, as the list of levels *after* the starting rendering.
/// `None` means "spec says no attempt".
fn spec_steps(rule: GNDR, primary: bool, form_short: bool, iw: bool, initialize: bool) -> Vec<Lvl> {
    let (all, with_initials) = match rule {
        GNDR::ByCite | GNDR::AllNames => (true, false),
        GNDR::AllNamesWithInitials => (true, true),
        GNDR::PrimaryName => (false, false),
        GNDR::PrimaryNameWithInitials => (false, true),
    };
    if !(all || primary) {
        return vec![];
    }
    let init_active = iw && initialize;
    if with_initials {
        // only 1(a), only with initialize-with set and initialize true
        return if init_active && form_short {
            vec![Lvl::Initials]
        } else {
            vec![]
        };
    }
    let mut v = vec![];
    if form_short && init_active {
        v.push(Lvl::Initials);
    }
    // (1b) / (2): full given names, unless the name already is full
    let already_full = !form_short && !init_active;
    if !already_full {
        v.push(Lvl::Full);
    }
    v
}

#[test]
fn spec_given_name_ladder_exhaustive() {
    let (style, fmt, nps) = style_and_fmt();
    let rules = [
        GNDR::AllNames,
        GNDR::AllNamesWithInitials,
        GNDR::PrimaryName,
        GNDR::PrimaryNameWithInitials,
        GNDR::ByCite,
    ];
    let mut checked = 0;
    let mut js_parity = vec![];
    for rule in rules {
        for primary in [true, false] {
            for form in [NameForm::Short, NameForm::Long] {
                for iw in [None, Some(".")] {
                    for initialize in [true, false] {
                        let mut el = NameEl::root_default();
                        el.form = Some(form);
                        el.initialize_with = iw.map(Into::into);
                        el.initialize = Some(initialize);
                        let s_el = NameEl {
                            form: Some(NameForm::Short),
                            ..el.clone()
                        };
                        let i_el = NameEl {
                            form: Some(NameForm::Long),
                            initialize: Some(true),
                            ..el.clone()
                        };
                        let f_el = NameEl {
                            form: Some(NameForm::Long),
                            initialize: Some(false),
                            ..el.clone()
                        };
                        let (e_s, e_i, e_f) = (
                            render(&style, &fmt, nps, &s_el, primary),
                            render(&style, &fmt, nps, &i_el, primary),
                            render(&style, &fmt, nps, &f_el, primary),
                        );
                        let classify = |e: &EdgeData| -> Option<Lvl> {
                            if *e == e_f {
                                Some(Lvl::Full)
                            } else if *e == e_i {
                                Some(Lvl::Initials)
                            } else if *e == e_s {
                                Some(Lvl::Short)
                            } else {
                                None
                            }
                        };
                        let mut data = DisambNameData {
                            ref_id: Atom::from("r"),
                            var: NameVariable::Author,
                            el: el.clone(),
                            value: person(),
                            primary,
                            all_same_family_name: false,
                        };
                        let start = classify(&data.single_name_edge_with(
                            &style,
                            &fmt,
                            nps,
                            Formatting::default(),
                            false,
                        ));
                        let mut observed = vec![];
                        let mut iter: SingleNameDisambIter = data.disamb_iter(rule);
                        let mut guard = 0;
                        while let Some(pass) = iter.next() {
                            guard += 1;
                            assert!(guard <= 2, "ladder must terminate within 2 steps");
                            data.apply_upto_pass(pass);
                            let lvl = classify(&data.single_name_edge_with(
                                &style,
                                &fmt,
                                nps,
                                Formatting::default(),
                                false,
                            ));
                            observed.push(lvl);
                        }
                        let iw_set = iw.is_some();
                        let expected: Vec<Option<Lvl>> =
                            spec_steps(rule, primary, form == NameForm::Short, iw_set, initialize)
                                .into_iter()
                                .map(Some)
                                .collect();
                        checked += 1;
                        // the sequence must never go down
                        let lv: Vec<Lvl> = std::iter::once(start)
                            .chain(observed.iter().copied())
                            .flatten()
                            .collect();
                        assert!(
                            lv.windows(2).all(|w| w[0] <= w[1]),
                            "ladder went down: {:?}",
                            lv
                        );
                        if observed == expected {
                            continue;
                        }
                        // Known, intentional citeproc-js parity: `*-with-initials` still expands
                        // `form="short"` to `form="long"` when `initialize-with` is unset or
                        // `initialize="false"` (names.rs `apply_upto_pass`: util_names_render.js:741-747,
                        // `apa-no-initials`). The spec says "no disambiguation attempt". Whether the
                        // step is taken is decided from the *initials* (global_name_disamb_passes,
                        // `NameReg.evalname`, citeproc_commonjs.js:23704-23722), see
                        // `disamb_spec_tests::with_initials_rules_decide_by_initials`.
                        let with_initials = matches!(
                            rule,
                            GNDR::AllNamesWithInitials | GNDR::PrimaryNameWithInitials
                        );
                        let spec_none = expected.is_empty();
                        if with_initials
                            && spec_none
                            && form == NameForm::Short
                            && !(iw_set && initialize)
                            && (primary || rule == GNDR::AllNamesWithInitials)
                        {
                            assert_eq!(observed.len(), 1, "{:?} {:?}", rule, el);
                            js_parity.push((rule, primary, iw_set, initialize));
                            continue;
                        }
                        panic!(
                            "ladder mismatch for rule={:?} primary={} form={:?} iw={:?} initialize={}\n  spec    = {:?}\n  code    = {:?}",
                            rule, primary, form, iw, initialize, expected, observed
                        );
                    }
                }
            }
        }
    }
    assert_eq!(checked, 80);
    // 2 with-initials rules, short form, 3 non-(iw && initialize) settings; primary-name rule
    // only for primary names: 3 * (1 + 1) + 3 * 1... counted rather than hard-coded:
    eprintln!(
        "ladder: {} name elements checked, {} intentional js-parity deviations: {:?}",
        checked,
        js_parity.len(),
        js_parity
    );
    assert!(!js_parity.is_empty());
}

/// "The assignment of year-suffixes ... additional letters are used once "z" is reached ("z",
/// "aa", "ab", ..., "az", "ba", etc.)": `to_bijective_base_26` is a bijection N+ -> {a..z}+
/// that is shortlex-ordered, checked against an independent odometer for 1..=20000.
#[test]
fn spec_year_suffix_letters_are_shortlex_bijective_base_26() {
    let mut odometer: Vec<u8> = vec![]; // digits 0..26, most significant first
    let mut prev: Option<String> = None;
    let mut seen = std::collections::HashSet::new();
    for n in 1u32..=20000 {
        // increment odometer (bijective: "z" -> "aa")
        let mut i = odometer.len();
        loop {
            if i == 0 {
                odometer.insert(0, 0);
                break;
            }
            i -= 1;
            if odometer[i] == 25 {
                odometer[i] = 0;
            } else {
                odometer[i] += 1;
                break;
            }
        }
        let want: String = odometer.iter().map(|d| (b'a' + d) as char).collect();
        let got = citeproc_io::utils::to_bijective_base_26(n).to_string();
        assert_eq!(got, want, "n = {}", n);
        if let Some(p) = &prev {
            assert!(
                (p.len(), p.as_str()) < (got.len(), got.as_str()),
                "{} !< {}",
                p,
                got
            );
        }
        assert!(seen.insert(got.clone()));
        prev = Some(got);
    }
    assert_eq!(citeproc_io::utils::to_bijective_base_26(26).as_str(), "z");
    assert_eq!(citeproc_io::utils::to_bijective_base_26(27).as_str(), "aa");
    assert_eq!(citeproc_io::utils::to_bijective_base_26(52).as_str(), "az");
    assert_eq!(citeproc_io::utils::to_bijective_base_26(53).as_str(), "ba");
    assert_eq!(citeproc_io::utils::to_bijective_base_26(702).as_str(), "zz");
    assert_eq!(
        citeproc_io::utils::to_bijective_base_26(703).as_str(),
        "aaa"
    );
}
