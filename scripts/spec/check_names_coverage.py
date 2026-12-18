#!/usr/bin/env python3
"""Coverage pass for the names area: one rule per statement unit that check_names.py does not cite."""
from __future__ import annotations

import itertools
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import harness  # noqa: E402
import check_names as cn  # noqa: E402
from check_names import (N, LIT, Opts, check, item, job, names_xml, render_list, same_as_js,  # noqa: E402
                         style, sort_items, POOL, label_text, INH, INH_ALT)
from harness import Outcome, PASS, FAIL, main, not_checkable, render, rule  # noqa: E402

harness.RULES.clear()  # drop the rules registered by importing check_names

_cache: dict = {}


def R(rid, rng, quote, method, key, fn):
    """register rule `rid` for line range `rng`; the check `fn` is shared via `key`."""
    def run():
        if key not in _cache:
            _cache[key] = fn()
        return _cache[key]
    rule(rid, rng, quote, method)(run)


JD, SS, TW = N("Doe", "J."), N("Smith", "S."), N("Williams", "T.")
ZZ = N("Zz", "Z.")


def dpea_job(dpea, names, uf, nas=None):
    a = f' name-as-sort-order="{nas}"' if nas else ""
    d = f' delimiter-precedes-et-al="{dpea}"' if dpea else ""
    return job(style(f'<names variable="author"><name{d} et-al-min="{len(names)}" et-al-use-first="{uf}"{a}/></names>'),
               [item(names)])


def dpl_job(dpl, names, nas=None):
    a = f' name-as-sort-order="{nas}"' if nas else ""
    d = f' delimiter-precedes-last="{dpl}"' if dpl else ""
    return job(style(f'<names variable="author"><name and="text"{d}{a}/></names>'), [item(names)])


def ex(label, j, exp):
    return (label, j, exp)


# ---------------------------------------------------------------------------
# cs:name intro, delimiter-precedes-et-al / -last examples
# ---------------------------------------------------------------------------
def f_intro():
    return check([ex("delim+and", job(style('<names variable="author"><name delimiter="; " and="text"/></names>'),
                                      [item([JD, SS, TW])]), "J. Doe; S. Smith; and T. Williams"),
                  ex("single", job(style('<names variable="author"><name initialize-with=". "/></names>'),
                                   [item([N("Doe", "John")])]), "J. Doe")])


R("cov-name-element", (1002, 1004), "cs:name describes formatting of individual names and separation of names", "examples", "intro", f_intro)


def f_dpea_ctx():
    cases = []
    for dpea in (None, "contextual"):
        cases += [ex(f"1/{dpea}", dpea_job(dpea, [JD, SS, TW], 1), "J. Doe et al."),
                  ex(f"2/{dpea}", dpea_job(dpea, [JD, SS, TW], 2), "J. Doe, S. Smith, et al."),
                  ex(f"3/{dpea}", dpea_job(dpea, [JD, SS, TW, ZZ], 3), "J. Doe, S. Smith, T. Williams, et al.")]
    return check(cases)


R("cov-dpea-contextual-default", (1021, 1022), "contextual (default): delimiter only for lists truncated to two or more names",
  "examples", "dpea_ctx", f_dpea_ctx)
R("cov-dpea-contextual-2", (1025, 1025), '2 names: "J. Doe, S. Smith, et al."', "example", "dpea_ctx", f_dpea_ctx)


def f_dpea_ain():
    return check([
        ex("first-1", dpea_job("after-inverted-name", [JD, SS, TW], 1, "first"), "Doe, J., et al."),
        ex("first-2", dpea_job("after-inverted-name", [JD, SS, TW], 2, "first"), "Doe, J., S. Smith et al."),
        ex("all-2", dpea_job("after-inverted-name", [JD, SS, TW], 2, "all"), "Doe, J., Smith, S., et al."),
        ex("none-2", dpea_job("after-inverted-name", [JD, SS, TW], 2, None), "J. Doe, S. Smith et al."),
    ])


R("cov-dpea-ain", (1027, 1029), "after-inverted-name: delimiter only if the preceding name is inverted (name-as-sort-order first)",
  "examples", "dpea_ain", f_dpea_ain)
R("cov-dpea-ain-1", (1031, 1031), '"Doe, J., et al."', "example", "dpea_ain", f_dpea_ain)
R("cov-dpea-ain-2", (1032, 1032), '"Doe, J., S. Smith et al."', "example", "dpea_ain", f_dpea_ain)


def f_dpea_always():
    return check([ex("1", dpea_job("always", [JD, SS], 1), "J. Doe, et al."),
                  ex("2", dpea_job("always", [JD, SS, TW], 2), "J. Doe, S. Smith, et al.")])


R("cov-dpea-always-1", (1036, 1036), '1 name: "J. Doe, et al."', "example", "dpea_always", f_dpea_always)
R("cov-dpea-always-2", (1037, 1037), '2 names: "J. Doe, S. Smith, et al."', "example", "dpea_always", f_dpea_always)


def f_dpea_never():
    return check([ex("1", dpea_job("never", [JD, SS], 1), "J. Doe et al."),
                  ex("2", dpea_job("never", [JD, SS, TW], 2), "J. Doe, S. Smith et al."),
                  ex("2-inverted", dpea_job("never", [JD, SS, TW], 2, "all"), "Doe, J., Smith, S. et al.")])


R("cov-dpea-never", (1039, 1039), "never: name delimiter is never used", "examples", "dpea_never", f_dpea_never)
R("cov-dpea-never-2", (1042, 1042), '2 names: "J. Doe, S. Smith et al."', "example", "dpea_never", f_dpea_never)


def f_dpl_ctx():
    cases = []
    for dpl in (None, "contextual"):
        cases += [ex(f"2/{dpl}", dpl_job(dpl, [JD, TW]), "J. Doe and T. Williams"),
                  ex(f"3/{dpl}", dpl_job(dpl, [JD, SS, TW]), "J. Doe, S. Smith, and T. Williams"),
                  ex(f"4/{dpl}", dpl_job(dpl, [JD, SS, TW, ZZ]), "J. Doe, S. Smith, T. Williams, and Z. Zz")]
    return check(cases)


R("cov-dpl-contextual-default", (1050, 1051), "contextual (default): delimiter only used for lists with three or more names",
  "examples", "dpl_ctx", f_dpl_ctx)
R("cov-dpl-ctx-2", (1053, 1053), '2 names: "J. Doe and T. Williams"', "example", "dpl_ctx", f_dpl_ctx)
R("cov-dpl-ctx-3", (1054, 1054), '3 names: "J. Doe, S. Smith, and T. Williams"', "example", "dpl_ctx", f_dpl_ctx)


def f_dpl_ain():
    return check([
        ex("2", dpl_job("after-inverted-name", [JD, TW], "first"), "Doe, J., and T. Williams"),
        ex("3", dpl_job("after-inverted-name", [JD, SS, TW], "first"), "Doe, J., S. Smith and T. Williams"),
        ex("3-all", dpl_job("after-inverted-name", [JD, SS, TW], "all"), "Doe, J., Smith, S., and Williams, T."),
    ])


R("cov-dpl-ain", (1056, 1058), "after-inverted-name: delimiter only used if the preceding name is inverted", "examples", "dpl_ain", f_dpl_ain)
R("cov-dpl-ain-1", (1060, 1060), '"Doe, J., and T. Williams"', "example", "dpl_ain", f_dpl_ain)
R("cov-dpl-ain-2", (1061, 1061), '"Doe, J., S. Smith and T. Williams"', "example", "dpl_ain", f_dpl_ain)


def f_dpl_always():
    return check([ex("2", dpl_job("always", [JD, TW]), "J. Doe, and T. Williams"),
                  ex("3", dpl_job("always", [JD, SS, TW]), "J. Doe, S. Smith, and T. Williams")])


R("cov-dpl-always", (1063, 1063), "always: name delimiter is always used", "examples", "dpl_always", f_dpl_always)
R("cov-dpl-always-2", (1065, 1065), '2 names: "J. Doe, and T. Williams"', "example", "dpl_always", f_dpl_always)
R("cov-dpl-always-3", (1066, 1066), '3 names: "J. Doe, S. Smith, and T. Williams"', "example", "dpl_always", f_dpl_always)


def f_dpl_never():
    return check([ex("2", dpl_job("never", [JD, TW]), "J. Doe and T. Williams"),
                  ex("3", dpl_job("never", [JD, SS, TW]), "J. Doe, S. Smith and T. Williams")])


R("cov-dpl-never-2", (1070, 1070), '2 names: "J. Doe and T. Williams"', "example", "dpl_never", f_dpl_never)
R("cov-dpl-never-3", (1071, 1071), '3 names: "J. Doe, S. Smith and T. Williams"', "example", "dpl_never", f_dpl_never)


# ---------------------------------------------------------------------------
# use-last example block, name-part definitions
# ---------------------------------------------------------------------------
def f_uselast_ex():
    ns = [N("Goffeau", "A."), N("Barrell", "B. G."), N("Bussey", "H."), N("Davis", "R. W."), N("Dujon", "B."),
          N("Feldmann", "H."), N("Mewes", "H. W."), N("Oliver", "S. G.")]
    x = '<names variable="author"><name initialize-with=" " et-al-min="8" et-al-use-first="6" et-al-use-last="true"/></names>'
    return check([ex("ex", job(style(x), [item(ns)]),
                     "A. Goffeau, B. G. Barrell, H. Bussey, R. W. Davis, B. Dujon, H. Feldmann, \u2026 S. G. Oliver"
                     .replace("A. Goffeau", "A. Goffeau"))])


def f_uselast_ex2():
    ns = [N("Goffeau", "A."), N("Barrell", "B. G."), N("Bussey", "H."), N("Davis", "R. W."), N("Dujon", "B."),
          N("Feldmann", "H."), N("Mewes", "H. W."), N("Oliver", "S. G.")]
    x = '<names variable="author"><name et-al-min="8" et-al-use-first="6" et-al-use-last="true"/></names>'
    return check([ex("ex", job(style(x), [item(ns)]),
                     "A. Goffeau, B. G. Barrell, H. Bussey, R. W. Davis, B. Dujon, H. Feldmann, \u2026 S. G. Oliver"
                     .replace("A. Goffeau", "A. Goffeau"))])


R("cov-use-last-example-block", (1099, 1099), "example block: A. Goffeau, ..., H. Feldmann, \u2026 S. G. Oliver (given names already initials)",
  "example", "ul_ex2", f_uselast_ex2)


def f_family_def():
    cases = []
    # family = surname minus particles and suffixes
    nm = N("Gogh", "Vincent", suffix="III", **{"non-dropping-particle": "van", "dropping-particle": "von"})
    x = '<names variable="author"><name><name-part name="family" text-case="uppercase"/></name></names>'
    cases.append(ex("family-only-uppercased", job(style(x), [item([nm])]), "Vincent von VAN GOGH III"))
    return check(cases)


R("cov-def-family", (1109, 1109), '"family" - surname minus any particles and suffixes', "example", "fam", f_family_def)


def f_given_def():
    cases = [ex("full", job(style('<names variable="author"><name/></names>'), [item([N("Doe", "John Edward")])]), "John Edward Doe"),
             ex("init", job(style('<names variable="author"><name initialize-with=". "/></names>'), [item([N("Doe", "John Edward")])]),
                "J. E. Doe"),
             ex("init-in-data", job(style('<names variable="author"><name/></names>'), [item([N("Doe", "J. E.")])]), "J. E. Doe")]
    return check(cases)


R("cov-def-given", (1110, 1110), '"given" - given names, either full ("John Edward") or initialized ("J. E.")', "examples", "given", f_given_def)


def f_dp_def():
    cases = []
    for g, dp, fam, exp in [("Ludwig", "van", "Beethoven", "Beethoven"), ("Alexander", "von", "Humboldt", "Humboldt")]:
        nm = N(fam, g, **{"dropping-particle": dp})
        cases.append(ex(fam, job(style('<names variable="author"><name form="short"/></names>'), [item([nm])]), exp))
        cases.append(ex(fam + "-long", job(style('<names variable="author"><name/></names>'), [item([nm])]), f"{g} {dp} {fam}"))
    return check(cases)


R("cov-def-dropping-particle", (1116, 1118), 'dropping-particle dropped when only the surname is shown ("Beethoven", "Humboldt")',
  "examples", "dp", f_dp_def)

not_checkable("cov-attributes-affecting-personal-names", (1120, 1120), "The attributes affecting personal names:",
              "informative: introductory sentence")


# ---------------------------------------------------------------------------
# name-as-sort-order, affixes on cs:name, name-part order
# ---------------------------------------------------------------------------
def f_nas():
    cases = []
    nm = [N("Doe", "John"), N("Roe", "Richard")]
    for nas, exp in [("first", "Doe, John, Richard Roe"), ("all", "Doe, John, Roe, Richard")]:
        cases.append(ex(nas, job(style(f'<names variable="author"><name name-as-sort-order="{nas}"/></names>'), [item(nm)]), exp))
    cases.append(ex("single", job(style('<names variable="author"><name name-as-sort-order="all"/></names>'), [item([nm[0]])]), "Doe, John"))
    return check(cases)


R("cov-nas-def", (1144, 1147), '"John Doe" becomes "Doe, John"; two values first/all', "examples", "nas", f_nas)
R("cov-nas-all", (1151, 1151), '"all" - attribute has an effect on all names', "examples", "nas", f_nas)


def f_name_aff():
    nm = [N("Doe", "J"), N("Roe", "R")]
    return same_as_js([("aff", job(style('<names variable="author"><name prefix="[" suffix="]" font-style="italic"/></names>'),
                                   [item(nm)], fmt="html"), "")])


R("cov-name-affixes-formatting", (1167, 1167), "cs:name may also carry affixes and formatting attributes (scope unspecified; agrees with citeproc-js)",
  "examples", "nameaff", f_name_aff)


def f_order():
    cases = []
    for key, form, nas, dm in itertools.product(["gogh", "hum", "gates", "both", "mao", "doe"], ["long", "short"], cn.NAS_V,
                                               ["never", "sort-only", "display-and-sort"]):
        o = Opts(form=form, nas=nas, demote=dm)
        a = f' name-as-sort-order="{nas}"' if nas else ""
        cases.append((f"{key}/{form}/{nas}/{dm}", job(style(f'<names variable="author"><name form="{form}"{a}/></names>',
                                                            style_attrs=f'demote-non-dropping-particle="{dm}"'), [item([POOL[key]])]),
                      render_list([POOL[key]], o)))
    return check(cases)


R("cov-order-depends-1", (1172, 1172), "the order of name-parts depends on the values of the form and ...", "exhaustive", "order", f_order)
R("cov-order-depends-2", (1173, 1173), "name-as-sort-order attributes, demote-non-dropping-particle and the script of the name", "exhaustive", "order", f_order)

VG = N("Gogh", "Vincent", suffix="III", **{"non-dropping-particle": "van"})


def name_job(nm, form="long", nas=None, dm=None):
    a = f' name-as-sort-order="{nas}"' if nas else ""
    sa = f'demote-non-dropping-particle="{dm}"' if dm else ""
    return job(style(f'<names variable="author"><name form="{form}"{a}/></names>', style_attrs=sa), [item([nm])])


def f_t_never():
    return check([ex(dm, name_job(VG, "long", "all", dm), "van Gogh, Vincent, III") for dm in ("never", "sort-only")])


R("cov-order-example-never", (1204, 1204), ":Example: [van] [Gogh], [Vincent] [], [III]", "example", "t_never", f_t_never)


def f_t_das():
    return check([ex("das", name_job(VG, "long", "all", "display-and-sort"), "Gogh, Vincent van, III"),
                  ex("default", name_job(VG, "long", "all"), "Gogh, Vincent van, III")])


R("cov-order-conditions-das", (1208, 1215), "long, name-as-sort-order, display-and-sort: family, given, dropping-particle, non-dropping-particle, suffix",
  "example", "t_das", f_t_das)
R("cov-order-example-das", (1217, 1217), ":Example: [Gogh], [Vincent] [] [van], [III]", "example", "t_das", f_t_das)


def f_t_short():
    return check([ex(f"{nas}/{dm}", name_job(VG, "short", nas, dm), "van Gogh") for nas in (None,) for dm in ("never", "display-and-sort")])


R("cov-order-conditions-short", (1221, 1224), "short: non-dropping-particles, family", "example", "t_short", f_t_short)
R("cov-order-example-short", (1226, 1226), ":Example: [van] [Gogh]", "example", "t_short", f_t_short)

not_checkable("cov-sorting-heading", (1230, 1230), "Sorting order of names in given-name family-name scripts", "informative: heading text of the sort-order tables")


def f_priority():
    cases = []
    # primary key beats the given name (tertiary)
    its = sort_items([[N("Beta", "Anna")], [N("Alpha", "Zed")]])
    st = style('<text variable="title"/>', citation_sort='<sort><key variable="author"/></sort>', layout_attrs='delimiter="|"')
    cases.append(ex("primary>tertiary", job(st, its), "T1|T0"))
    # secondary (particles) beats tertiary (given), demoted
    its = sort_items([[N("Berg", "Zed", **{"non-dropping-particle": "de"})], [N("Berg", "Anna", **{"non-dropping-particle": "van"})]])
    st = style('<text variable="title"/>', citation_sort='<sort><key variable="author"/></sort>', layout_attrs='delimiter="|"',
               style_attrs='demote-non-dropping-particle="sort-only"')
    cases.append(ex("secondary>tertiary", job(st, its), "T0|T1"))
    # tertiary (given) beats suffix
    its = sort_items([[N("Berg", "Zed")], [N("Berg", "Anna", suffix="III")]])
    cases.append(ex("tertiary>suffix", job(st, its), "T1|T0"))
    # suffix last key
    its = sort_items([[N("Berg", "Anna", suffix="Jr.")], [N("Berg", "Anna", suffix="III")]])
    cases.append(ex("suffix", job(st, its), "T1|T0"))
    return check(cases)


R("cov-sort-keys-priority", (1232, 1232), "The sort keys are listed in descending order of priority", "examples", "prio", f_priority)


def f_cjk():
    mao = N("\u6bdb", "\u6cfd\u4e1c")
    return check([ex("long", job(style('<names variable="author"><name/></names>'), [item([mao])]), "\u6bdb\u6cfd\u4e1c"),
                  ex("long-nas", job(style('<names variable="author"><name name-as-sort-order="all"/></names>'), [item([mao])]),
                     "\u6bdb\u6cfd\u4e1c")])


R("cov-cjk-long-order", (1263, 1266), "long: family, given (family-name given-name scripts)", "examples", "cjk", f_cjk)
R("cov-cjk-example", (1268, 1268), ":Example: Mao Zedong in Chinese characters", "example", "cjk", f_cjk)


def f_article_strip():
    cases = []
    lits = [("The Aardvark Inc", "Banana Corp", "Lemon Ltd"), ("An Orange Co", "Lemon Ltd", "Pear Co"), ("A Zebra Co", "Lemon Ltd", "Pear Co")]
    for trio in lits:
        its = sort_items([[LIT(x)] for x in trio])
        def key(s):
            for art in ("the ", "an ", "a "):
                if s.lower().startswith(art):
                    return s[len(art):].lower()
            return s.lower()
        order = sorted(range(3), key=lambda i: key(trio[i]))
        st = style('<text variable="title"/>', citation_sort='<sort><key variable="author"/></sort>', layout_attrs='delimiter="|"')
        cases.append(ex(trio[0], job(st, its), "|".join(f"T{i}" for i in order)))
    return check(cases)


R("cov-nonpersonal-article-strip", (1284, 1286), 'English articles at the start of a non-personal name are stripped for sorting', "examples",
  "artstrip", f_article_strip)


# ---------------------------------------------------------------------------
# name-part
# ---------------------------------------------------------------------------
def f_np_children():
    nm = N("Doe", "John")
    cases = [ex("one-given", job(style('<names variable="author"><name><name-part name="given" text-case="uppercase"/></name></names>'), [item([nm])]), "JOHN Doe"),
             ex("one-family", job(style('<names variable="author"><name><name-part name="family" text-case="uppercase"/></name></names>'), [item([nm])]), "John DOE"),
             ex("two", job(style('<names variable="author"><name><name-part name="family" text-case="uppercase"/>'
                                 '<name-part name="given" text-case="lowercase"/></name></names>'), [item([nm])]), "john DOE")]
    return check(cases)


R("cov-name-part-children", (1291, 1293), "cs:name may contain one or two cs:name-part children carrying name=given|family", "examples", "np", f_np_children)


def f_np_given():
    cases = []
    for key, nas, dm in itertools.product(["doe", "hum", "gogh", "both"], cn.NAS_V, ["never", "display-and-sort"]):
        o = Opts(nas=nas, demote=dm, g_case="uppercase", g_aff=("\u2039", "\u203a"))
        cases.append((f"{key}/{nas}/{dm}", job(style(names_xml(o), style_attrs=f'demote-non-dropping-particle="{dm}"'), [item([POOL[key]])]),
                      render_list([POOL[key]], o)))
    return check(cases)


R("cov-name-part-given", (1295, 1297), "given: formatting and text-case affect given and dropping-particle; affixes surround given, enclosing demoted particles",
  "exhaustive", "npg", f_np_given)


def f_np_family():
    cases = []
    for key, nas, dm in itertools.product(["doe", "hum", "gogh", "gates", "hakim"], cn.NAS_V, ["never", "display-and-sort"]):
        if key == "hum" and nas is None:
            continue
        o = Opts(nas=nas, demote=dm, f_case="uppercase", f_aff=("[", "]"))
        cases.append((f"{key}/{nas}/{dm}", job(style(names_xml(o), style_attrs=f'demote-non-dropping-particle="{dm}"'), [item([POOL[key]])]),
                      render_list([POOL[key]], o)))
    return check(cases)


R("cov-name-part-family", (1299, 1302), "family: formatting and text-case affect family and non-dropping-particle; affixes surround family, enclosing preceding particles and (non-inverted) the suffix",
  "exhaustive", "npf", f_np_family)


def f_suffix_nf():
    nm = N("Gates", "Bill", suffix="III")
    x = '<names variable="author"><name><name-part name="family" text-case="uppercase" font-style="italic"/><name-part name="given" text-case="lowercase"/></name></names>'
    return check([ex("suffix", job(style(x), [item([nm])], fmt="html"), "bill <i>GATES</i> III")])


R("cov-suffix-not-formatted", (1304, 1304), 'The "suffix" name-part is not subject to name-part formatting', "example", "sufnf", f_suffix_nf)


def f_np_example():
    x = '<names variable="author"><name><name-part name="family" text-case="uppercase"/></name></names>'
    cases = [ex("jane", job(style(x), [item([N("Doe", "Jane")])]), "Jane DOE")]
    # use of name-part does not influence which / in what order
    for nas in cn.NAS_V:
        a = f' name-as-sort-order="{nas}"' if nas else ""
        base = job(style(f'<names variable="author"><name{a}/></names>'), [item([VG])])
        withp = job(style(f'<names variable="author"><name{a}><name-part name="family" font-weight="normal"/></name></names>'), [item([VG])])
        b = render([base])[0]
        cases.append((f"order/{nas}", withp, b))
    return check(cases)


R("cov-name-part-no-influence", (1305, 1306), 'name-part elements do not influence which / in what order name-parts are rendered; example "Jane DOE"',
  "examples", "npex", f_np_example)


# ---------------------------------------------------------------------------
# et-al
# ---------------------------------------------------------------------------
def f_etal_el():
    names = [N(f"F{i}", f"G{i}") for i in range(4)]
    base = '<name et-al-min="3" et-al-use-first="1"/>'
    cases = [ex("default", job(style(f'<names variable="author">{base}<et-al/></names>'), [item(names)]), "G0 F0 et al."),
             ex("no-element", job(style(f'<names variable="author">{base}</names>'), [item(names)]), "G0 F0 et al."),
             ex("term", job(style(f'<names variable="author">{base}<et-al term="et-al"/></names>'), [item(names)]), "G0 F0 et al."),
             ex("others", job(style(f'<names variable="author">{base}<et-al term="and others"/></names>'), [item(names)]), "G0 F0 and others")]
    return check(cases)


R("cov-etal-element", (1318, 1320), "et-al abbreviation can be customized with the optional cs:et-al element following cs:name", "examples", "etal", f_etal_el)
R("cov-etal-term-attr", (1331, 1331), 'term attribute: "et-al" (default) or "and others"', "examples", "etal", f_etal_el)


def f_etal_fmt():
    names = [N(f"F{i}", f"G{i}") for i in range(4)]
    x = '<names variable="author"><name et-al-min="3" et-al-use-first="1"/><et-al font-style="italic"/></names>'
    return check([ex("italic", job(style(x), [item(names)], fmt="html"), "G0 F0 <i>et al.</i>")])


R("cov-etal-formatting", (1322, 1323), "formatting attributes may be used on cs:et-al, e.g. to italicize the et-al term", "example", "etalf", f_etal_fmt)


# ---------------------------------------------------------------------------
# substitute
# ---------------------------------------------------------------------------
def f_subst_main():
    cases = []
    it = {"id": "i", "type": "book", "title": "TITLE", "editor": [N("Ee", "E")]}
    x = ('<macro name="author"><names variable="author"><substitute><names variable="editor"/><text macro="title"/></substitute></names></macro>')
    mac = x + '<macro name="title"><text variable="title"/></macro>'
    st = style('<text macro="author"/>', macros=mac)
    cases.append(ex("editor", job(st, [it]), "E Ee"))
    cases.append(ex("title", job(st, [{"id": "i", "type": "book", "title": "TITLE"}]), "TITLE"))
    cases.append(ex("author", job(st, [dict(it, author=[N("Aa", "A")])]), "A Aa"))
    return check(cases)


def f_subst_children():
    it = {"id": "i", "type": "book", "title": "TITLE", "editor": [N("Ee", "E")], "container-title": "CT"}
    cases = []
    for inner, exp in [('<text variable="title"/>', "TITLE"), ('<names variable="editor"/>', "E Ee"),
                       ('<group><text variable="title"/><text value="!"/></group>', "TITLE!"),
                       ('<choose><if variable="title"><text variable="title"/></if></choose>', "TITLE"),
                       ('<names variable="translator"/><names variable="editor"/>', "E Ee"),
                       ('<names variable="translator"/><text variable="title"/><names variable="editor"/>', "TITLE")]:
        cases.append(ex(inner, job(style(f'<names variable="author"><substitute>{inner}</substitute></names>'), [it]), exp))
    return check(cases)


def f_subst_shorthand():
    E = [N(f"E{i}", f"Given{i}") for i in range(4)]
    it = {"id": "i", "type": "book", "title": "T", "editor": E}
    x = ('<names variable="author"><name initialize-with=". " name-as-sort-order="all" and="text" et-al-min="3" et-al-use-first="1"/>'
         '<et-al term="and others"/><substitute><names variable="editor"/></substitute></names>')
    o = Opts(initialize=True, iw=". ", nas="all", and_="text", min=3, uf=1, etal_term="and others")
    return check([ex("shorthand", job(style(x), [it]), render_list(E, o))])


def f_subst_rest():
    it = {"id": "i", "type": "book", "title": "TITLE", "editor": [N("Ee", "E")]}
    cases = []
    st = style('<group delimiter="|"><names variable="author"><substitute><names variable="editor"/></substitute></names>'
               '<names variable="editor"/><text variable="title"/></group>')
    cases.append(ex("suppressed", job(st, [it]), "E Ee|TITLE"))
    st = style('<group delimiter="|"><text variable="title"/><names variable="author"><substitute><text variable="title"/></substitute></names></group>')
    cases.append(ex("earlier-not-suppressed", job(st, [it]), "TITLE|TITLE"))
    return check(cases)


R("cov-substitute-intro", (1342, 1348), "substitute: last child, adds substitution when the names variables are empty; rendering elements; shorthand names",
  "examples", "sub1", lambda: _merge(f_subst_main(), f_subst_children(), f_subst_shorthand()))
R("cov-substitute-rest", (1349, 1356), "first non-empty substitute used; substituted variables suppressed; earlier-rendered not suppressed; example author->editor->title macro",
  "examples", "sub2", lambda: _merge(f_subst_main(), f_subst_rest()))


def _merge(*outs):
    order = {"FAIL": 0, "JS-PARITY": 1, "PASS": 2}
    worst = min(outs, key=lambda o: order[o.status])
    ex_ = [e for o in outs for e in o.examples]
    return Outcome(worst.status, "; ".join(o.detail for o in outs if o.detail), sum(o.cases for o in outs), ex_[:4])


# ---------------------------------------------------------------------------
# label
# ---------------------------------------------------------------------------
def f_label_basic():
    cases = []
    for var in ("editor", "translator"):
        for n in (1, 2):
            names = [N("Aa", "A"), N("Bb", "B")][:n]
            it = item(names, var=var)
            for pos in ("after", "before"):
                if pos == "after":
                    x = f'<names variable="{var}"><name/><label prefix=" (" suffix=")"/></names>'
                    exp = f"{render_list(names, Opts())} ({label_text(var, 'long', n > 1)})"
                else:
                    x = f'<names variable="{var}"><label suffix=": "/><name/></names>'
                    exp = f"{label_text(var, 'long', n > 1)}: {render_list(names, Opts())}"
                cases.append((f"{var}/{n}/{pos}", job(style(x), [it]), exp))
    return check(cases)


R("cov-label-intro", (1372, 1372), "a cs:label element may optionally be included in cs:names", "examples", "lab", f_label_basic)
R("cov-label-position", (1373, 1375), "label must appear before substitute; position relative to cs:name determines order", "examples", "lab", f_label_basic)


def f_label_novar():
    cases = []
    for form in ("long", "short"):
        ed, tr = [N("Aa", "A")], [N("Bb", "B"), N("Cc", "C")]
        it = item(ed, var="editor", translator=tr)
        x = f'<names variable="editor translator" delimiter="; "><label form="{form}" prefix=" (" suffix=")"/></names>'
        cases.append((form, job(style(x), [it]), f"A Aa ({label_text('editor', form, False)}); B Bb, C Cc ({label_text('translator', form, True)})"))
    return check(cases)


R("cov-label-variable", (1376, 1377), "cs:label does not carry variable; it uses the parent's variables", "examples", "lab2", f_label_novar)


def f_label_forms():
    cases = []
    it = item([N("Aa", "A")], var="editor")
    it2 = item([N("Aa", "A"), N("Bb", "B")], var="editor")
    for form in ("long", "short", "verb", "verb-short", "symbol"):
        for i, itx in enumerate((it, it2)):
            nm = render_list(itx["editor"], Opts())
            cases.append((f"{form}/{i}", job(style(f'<names variable="editor"><name/><label form="{form}" prefix=", "/></names>'), [itx]),
                          f"{nm}, {label_text('editor', form, i == 1)}"))
    cases.append(("default", job(style('<names variable="editor"><name/><label prefix=", "/></names>'), [it]), "A Aa, editor"))
    return check(cases)


R("cov-label-form-verb", (1378, 1379), 'form may also be "verb" or "verb-short"; allowed values listed', "exhaustive", "labf", f_label_forms)
R("cov-label-form-long", (1381, 1381), '"long" (default): "editor" and "editors"', "exhaustive", "labf", f_label_forms)
R("cov-label-form-short", (1382, 1382), '"short": "ed." and "eds."', "exhaustive", "labf", f_label_forms)
R("cov-label-form-verb-val", (1383, 1383), '"verb": "edited by"', "exhaustive", "labf", f_label_forms)
R("cov-label-form-verb-short", (1384, 1384), '"verb-short": "ed."', "exhaustive", "labf", f_label_forms)


def f_label_symbol():
    # no symbol form exists for the editor term in en-US: processors fall back (short, then long)
    it = item([N("Aa", "A"), N("Bb", "B")], var="editor")
    cases = [ex("symbol", job(style('<names variable="editor"><name/><label form="symbol" prefix=", "/></names>'), [it]),
                "A Aa, B Bb, eds.")]
    # a term that does have a symbol form: section-like terms are not name variables; check the fallback chain is used
    return check(cases)


R("cov-label-form-symbol", (1385, 1385), '"symbol": e.g. section sign; falls back to short when the term has no symbol form', "examples", "labs", f_label_symbol)


# ---------------------------------------------------------------------------
# particles
# ---------------------------------------------------------------------------
def f_json_names():
    ns = [N("Gogh", "Vincent", **{"non-dropping-particle": "van"}), N("Humboldt", "Alexander", **{"dropping-particle": "von"}),
          N("Hakim", "Tawfiq", **{"non-dropping-particle": "al-"})]
    x = '<names variable="author"><name delimiter="; "/></names>'
    xs = '<names variable="author"><name delimiter="; " form="short"/></names>'
    return check([ex("long", job(style(x), [item(ns)]), "Vincent van Gogh; Alexander von Humboldt; Tawfiq al-Hakim"),
                  ex("short", job(style(xs), [item(ns)]), "van Gogh; Humboldt; al-Hakim")])


R("cov-particle-json", (1925, 1925), "JSON example: van Gogh / von Humboldt / al-Hakim deconstructed into name parts", "example", "json", f_json_names)


def f_short_particle():
    return check([ex("vg", name_job(N("Gogh", "Vincent", **{"non-dropping-particle": "van"}), "short"), "van Gogh"),
                  ex("hakim", name_job(N("Hakim", "Tawfiq", **{"non-dropping-particle": "al-"}), "short"), "al-Hakim"),
                  ex("hum", name_job(N("Humboldt", "Alexander", **{"dropping-particle": "von"}), "short"), "Humboldt")])


R("cov-particle-surname-only", (1947, 1948), 'When just the surname is shown, only the non-dropping-particle is kept ("(V)an Gogh", "al-Hakim", "Humboldt"; the capital V is sentence case)',
  "examples", "shortp", f_short_particle)


def sort_case(names, dm, exp_order, label):
    its = sort_items([[x] for x in names])
    st = style('<text variable="title"/>', citation_sort='<sort><key variable="author"/></sort>', layout_attrs='delimiter="|"',
               style_attrs=f'demote-non-dropping-particle="{dm}"')
    return ex(label, job(st, its), "|".join(f"T{i}" for i in exp_order))


GOGH = N("Gogh", "Vincent", **{"non-dropping-particle": "van"})


def f_sort_a():
    cases = []
    # primary key "van Gogh" (under V): after Gruber, before Vermeer
    cases.append(sort_case([N("Gruber", "A"), GOGH, N("Vermeer", "J")], "never", [0, 1, 2], "primary-van-gogh"))
    # secondary key "" : particles empty-string dp -> the dropping particle is the secondary key
    cases.append(sort_case([N("Gogh", "Vincent", **{"non-dropping-particle": "van", "dropping-particle": "von"}),
                            N("Gogh", "Vincent", **{"non-dropping-particle": "van", "dropping-particle": "de"})], "never", [1, 0], "secondary-dp"))
    # tertiary key "Vincent"
    cases.append(sort_case([GOGH, N("Gogh", "Adam", **{"non-dropping-particle": "van"})], "never", [1, 0], "tertiary-given"))
    return check(cases)


R("cov-sort-a-primary", (1962, 1962), 'Sort order A primary sort key: "van Gogh"', "examples", "sorta", f_sort_a)
R("cov-sort-a-secondary", (1963, 1963), 'Sort order A secondary sort key: ""', "examples", "sorta", f_sort_a)
R("cov-sort-a-tertiary", (1964, 1964), 'Sort order A tertiary sort key: "Vincent"', "examples", "sorta", f_sort_a)


def f_sort_b():
    cases = []
    for dm in ("sort-only", "display-and-sort"):
        cases.append(sort_case([N("Gruber", "A"), GOGH, N("Vermeer", "J")], dm, [1, 0, 2], f"primary-gogh/{dm}"))
        cases.append(sort_case([N("Gogh", "Vincent", **{"non-dropping-particle": "van"}), N("Gogh", "Anna", **{"non-dropping-particle": "de"})], dm,
                               [1, 0], f"secondary-van/{dm}"))
        cases.append(sort_case([N("Gogh", "Vincent", **{"non-dropping-particle": "van"}), N("Gogh", "Anna", **{"non-dropping-particle": "van"})], dm,
                               [1, 0], f"tertiary-given/{dm}"))
    return check(cases)


R("cov-sort-b-heading", (1966, 1966), "Sort order B: non-dropping-particle demoted", "examples", "sortb", f_sort_b)
R("cov-sort-b-primary", (1968, 1968), 'Sort order B primary sort key: "Gogh"', "examples", "sortb", f_sort_b)
R("cov-sort-b-secondary", (1969, 1969), 'Sort order B secondary sort key: "van"', "examples", "sortb", f_sort_b)
R("cov-sort-b-tertiary", (1970, 1970), 'Sort order B tertiary sort key: "Vincent"', "examples", "sortb", f_sort_b)


def f_demote_vals():
    cases = []
    # every allowed value is accepted and the default is display-and-sort
    for dm, exp in [("never", "van Gogh, Vincent"), ("sort-only", "van Gogh, Vincent"), ("display-and-sort", "Gogh, Vincent van")]:
        cases.append(ex(dm, name_job(N("Gogh", "Vincent", **{"non-dropping-particle": "van"}), "long", "all", dm), exp))
    cases.append(ex("default", name_job(N("Gogh", "Vincent", **{"non-dropping-particle": "van"}), "long", "all"), "Gogh, Vincent van"))
    return check(cases)


R("cov-demote-customise-1", (1972, 1972), "The handling of the non-dropping-particle can be customized with the", "examples", "dem", f_demote_vals)
R("cov-demote-customise-2", (1973, 1973), "demote-non-dropping-particle option", "examples", "dem", f_demote_vals)
R("cov-demote-def", (1975, 1977), 'demote-non-dropping-particle sets display and sorting behavior in inverted names ("Gogh, Vincent van"); allowed values',
  "examples", "dem", f_demote_vals)


def f_demote_never():
    cases = [ex("vg", name_job(N("Gogh", "Vincent", **{"non-dropping-particle": "van"}), "long", "all", "never"), "van Gogh, Vincent"),
             ex("hum", name_job(N("Humboldt", "Alexander", **{"dropping-particle": "von"}), "long", "all", "never"), "Humboldt, Alexander von")]
    cases.append(sort_case([N("Gruber", "A"), GOGH, N("Vermeer", "J")], "never", [0, 1, 2], "appears-under-V"))
    return check(cases)


R("cov-demote-never", (1979, 1983), 'never: non-dropping-particle part of the family name; "van Gogh, Vincent", "Humboldt, Alexander von"; appears under V',
  "examples", "demn", f_demote_never)


# ---------------------------------------------------------------------------
# inheritance
# ---------------------------------------------------------------------------
def deps_for(attr):
    if attr == "et-al-subsequent-use-first":
        return {"et-al-min": 4, "et-al-use-first": 1, "et-al-subsequent-min": 2}
    if attr == "et-al-subsequent-min":
        return {"et-al-min": 4, "et-al-use-first": 1, "et-al-subsequent-use-first": 1}
    if attr == "delimiter-precedes-et-al":
        return {"et-al-min": 4, "et-al-use-first": 1}
    if attr == "et-al-use-last":
        return {"et-al-min": 5, "et-al-use-first": 2}
    if attr == "et-al-min":
        return {"et-al-use-first": 1}
    if attr == "et-al-use-first":
        return {"et-al-min": 4}
    return {}


def inherit_attr_check(attrs):
    cases = []
    for attr in attrs:
        val = INH[attr][1]
        deps = deps_for(attr)
        sub = attr.startswith("et-al-subsequent")
        for level in ("style", "citation", "bibliography"):
            for mode in ("citation", "bibliography"):
                applies = level == "style" or level == mode
                eff = {attr: val, **deps} if applies else {}
                o = cn.opts_from(eff)
                sub_ok = sub and mode == "citation"
                exp = cn.inh_expected(o, False) + ("\n" + cn.inh_expected(o, True) if sub_ok else "")
                cases.append((f"{attr}/{level}/{mode}", cn.inh_job({level: {attr: val, **deps}}, mode=mode, subsequent=sub_ok), exp))
    return check(cases)


def _attrs(*names):
    return lambda: inherit_attr_check(names)


R("cov-inherit-intro-1", (2016, 2016), "Attributes for cs:names and cs:name may also be set on", "examples", "inh_and", _attrs("and", "name-delimiter"))
R("cov-inherit-intro-2", (2017, 2018), "cs:style, cs:citation and cs:bibliography, eliminating repetition", "examples", "inh_and", _attrs("and", "name-delimiter"))


def f_names_level():
    it = item([N("Aa", "A")], editor=[N("Ee", "E")])
    x = '<names variable="author editor"/>'
    return check([ex("style", job(style(x, style_attrs='names-delimiter="; "'), [it]), "A Aa; E Ee"),
                  ex("citation", job(style(x, citation_attrs='names-delimiter="; "'), [it]), "A Aa; E Ee")])


R("cov-inherit-intro-3", (2019, 2019), "cs:names and cs:name elements", "examples", "inh_names", f_names_level)
R("cov-inherit-list-and", (2021, 2021), "inheritable attributes: and", "exhaustive", "inh_and", _attrs("and", "name-delimiter"))
R("cov-inherit-list-2", (2022, 2022), "delimiter-precedes-et-al, delimiter-precedes-last, et-al-min", "exhaustive", "inh_2",
  _attrs("delimiter-precedes-et-al", "delimiter-precedes-last", "et-al-min"))
R("cov-inherit-list-3", (2023, 2023), "et-al-use-first, et-al-use-last, et-al-subsequent-min", "exhaustive", "inh_3",
  _attrs("et-al-use-first", "et-al-use-last", "et-al-subsequent-min"))
R("cov-inherit-list-4", (2024, 2024), "et-al-subsequent-use-first, initialize, initialize-with", "exhaustive", "inh_4",
  _attrs("et-al-subsequent-use-first", "initialize", "initialize-with"))
R("cov-inherit-list-5", (2025, 2025), "name-as-sort-order, sort-separator, and the aliases name-form / name-delimiter", "exhaustive", "inh_5",
  _attrs("name-as-sort-order", "sort-separator", "name-form", "name-delimiter"))


def f_levels():
    return check([c for c in cn_levels()])


def cn_levels():
    cases = []
    for attr in ("and", "name-delimiter", "name-as-sort-order"):
        val, alt = INH[attr][1], INH_ALT[attr]
        for mode in ("citation", "bibliography"):
            for lab, levels, eff in [
                ("style-only", {"style": {attr: val}}, {attr: val}),
                ("citation-over-style", {"style": {attr: alt}, "citation": {attr: val}}, {attr: val if mode == "citation" else alt}),
                ("bib-over-style", {"style": {attr: alt}, "bibliography": {attr: val}}, {attr: val if mode == "bibliography" else alt}),
            ]:
                cases.append((f"{attr}/{mode}/{lab}", cn.inh_job(levels, mode=mode), cn.inh_expected(cn.opts_from(eff))))
    return cases


R("cov-inherit-scope", (2030, 2030), "When an inheritable name attribute is set on cs:style, cs:citation or cs:bibliography,", "exhaustive", "inh_levels", f_levels)

if __name__ == "__main__":
    sys.exit(main("names_coverage", "Names (coverage pass)"))
