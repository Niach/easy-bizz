#!/usr/bin/env python3
"""Derive invalid ZUGFeRD fixtures from our own valid samples.

Usage:
  mutate.py generate SAMPLES CANDIDATES
      Writes one file per mutation to CANDIDATES/<profile>/: for every distinct
      element path of a sample, the first element removed, doubled and, for a
      leaf, given a wrong value (an amount also one cent too many). Paths a former sample of the profile had are
      skipped, so that each sample adds only what is new in it. Then each sample
      with every VAT category code in turn, the two smallest of a profile also
      without what a category needs (VAT_DROPS), and to CANDIDATES/special/ the
      cases of SPECIAL.
  mutate.py select CANDIDATES FIXTURES GOLDEN...
      Copies a small subset to FIXTURES that fires every rule, and has every
      schema verdict, the full set has in the GOLDEN files (greedy set cover),
      and all of special/.

Needs lxml. Run with python3 -I. The whole procedure is in README.md: all candidates
are checked once, the subset is committed.
"""

import copy
import json
import re
import shutil
import sys
from decimal import Decimal
from pathlib import Path

from lxml import etree

PROFILES = ("basic", "en16931", "extended")

VAT_CATEGORIES = ("S", "Z", "E", "AE", "K", "G", "O", "L", "M")

# What a category needs: gone, in the two smallest samples.
VAT_DROPS = {
    "no-ids": ["{*}SpecifiedTaxRegistration"],
    "no-delivery": ["{*}ApplicableHeaderTradeDelivery/*", "{*}BillingSpecifiedPeriod"],
    "no-line-tax": ["{*}SpecifiedLineTradeSettlement/{*}ApplicableTradeTax"],
}

BASIC, EN16931, EXTENDED = (
    "basic/invoice.xml",
    "en16931/invoice.xml",
    "extended/invoice.xml",
)
CORE = "urn:cen.eu:en16931:2017"
# file name -> sample, text, replacement (first occurrence).
SPECIAL = {
    # BT-24: how the profile is picked.
    "bt24-basic-zugferd-2.0.xml": (BASIC, "urn:factur-x.eu:1p0:basic", "urn:zugferd.de:2p0:basic"),
    "bt24-extended-zugferd-2.0.xml": (EXTENDED, "urn:factur-x.eu:1p0:extended", "urn:zugferd.de:2p0:extended"),
    "bt24-basic-as-en16931.xml": (BASIC, f"{CORE}#compliant#urn:factur-x.eu:1p0:basic", CORE),
    "bt24-en16931-as-basic.xml": (EN16931, CORE, f"{CORE}#compliant#urn:factur-x.eu:1p0:basic"),
    "bt24-extended-as-basic.xml": (EXTENDED, "#conformant#urn:factur-x.eu:1p0:extended", "#compliant#urn:factur-x.eu:1p0:basic"),
    "bt24-extended-as-en16931.xml": (EXTENDED, "#conformant#urn:factur-x.eu:1p0:extended", ""),
    "bt24-basic-as-minimum.xml": (BASIC, f"{CORE}#compliant#urn:factur-x.eu:1p0:basic", "urn:factur-x.eu:1p0:minimum"),
    "bt24-basic-as-basicwl-zugferd-2.0.xml": (BASIC, f"{CORE}#compliant#urn:factur-x.eu:1p0:basic", "urn:zugferd.de:2p0:basicwl"),
    "bt24-comfort-unknown.xml": (EN16931, CORE, f"{CORE}#conformant#urn:factur-x.eu:1p0:comfort"),
    "bt24-upper-case.xml": (BASIC, "factur-x.eu:1p0:basic", "factur-x.eu:1p0:BASIC"),
    "bt24-white-space.xml": (EN16931, f">{CORE}<", f"> {CORE}\n<"),
    "bt24-comment-inside.xml": (EN16931, f">{CORE}<", ">urn:cen.eu:<!-- -->en16931:2017<"),
    # BR-FXEXT-S-09b: the VAT amount may differ by one cent per line and allowance.
    **{
        # Four lines, an allowance and the shipping at 19 %.
        f"extended-6-amounts-vat-plus-{c:02}.xml": (
            "extended/shipping-costs.xml",
            "CalculatedAmount>38.86<",
            f"CalculatedAmount>{38.86 + c / 100:.2f}<",
        )
        for c in range(1, 10)
    },
    **{
        f"extended-1-line-vat-plus-{c:02}.xml": (
            EXTENDED,
            "CalculatedAmount>28.31<",
            f"CalculatedAmount>{28.31 + c / 100:.2f}<",
        )
        for c in (1, 2, 3)
    },
}


def path_of(el):
    """The path of `el`, with allowances and charges, and the kinds of
    referenced documents, told apart."""
    names = []
    while el is not None:
        name = etree.QName(el).localname
        if name == "SpecifiedTradeAllowanceCharge":
            name += "=" + el.findtext("{*}ChargeIndicator/{*}Indicator", "")
        elif name == "AdditionalReferencedDocument":
            name += "=" + el.findtext("{*}TypeCode", "")
        names.append(name)
        el = el.getparent()
    return "/".join(reversed(names))


def wrong_value(el):
    text = (el.text or "").strip()
    name = etree.QName(el).localname
    if name.endswith("DateTimeString"):
        return "20261399"
    if re.fullmatch(r"-?\d+(\.\d+)?", text):
        return f"{float(text) + 1000.001:.3f}"
    return "" if name in ("ID", "Name") else "XX"


def write(root, path):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(etree.tostring(root, xml_declaration=True, encoding="UTF-8") + b"\n")


def generate(samples, out):
    parser = etree.XMLParser(remove_blank_text=True, remove_comments=True)
    count = 0
    for profile in PROFILES:
        seen = set()
        by_size = sorted(
            (samples / profile).glob("*.xml"), key=lambda p: (p.stat().st_size, p.name)
        )
        for rank, sample in enumerate(by_size):
            root = etree.parse(str(sample), parser).getroot()
            tag = sample.stem
            for code in VAT_CATEGORIES:
                doc = copy.deepcopy(root)
                for el in doc.iter("{*}CategoryCode"):
                    el.text = code
                write(doc, out / profile / f"{tag}.vat-{code}.xml")
                count += 1
                if rank >= 2:
                    continue
                for kind, names in VAT_DROPS.items():
                    bare = copy.deepcopy(doc)
                    for name in names:
                        for el in bare.findall(f".//{name}"):
                            el.getparent().remove(el)
                    write(bare, out / profile / f"{tag}.vat-{code}-{kind}.xml")
                    count += 1
            for index, el in enumerate(root.iter("*")):
                path = path_of(el)
                if el is root or path in seen:
                    continue
                seen.add(path)
                kinds = ["drop", "twice"] + ([] if len(el) else ["wrong"])
                if path.endswith("Amount") and not len(el):
                    kinds.append("cent")
                for kind in kinds:
                    doc = copy.deepcopy(root)
                    target = list(doc.iter("*"))[index]
                    if kind == "drop":
                        target.getparent().remove(target)
                    elif kind == "twice":
                        target.addnext(copy.deepcopy(target))
                    elif kind == "cent":
                        target.text = str(Decimal(target.text.strip()) + Decimal("0.01"))
                    else:
                        target.text = wrong_value(target)
                    name = f"{tag}.{index:03}-{etree.QName(el).localname}-{kind}.xml"
                    write(doc, out / profile / name)
                    count += 1
    for name, (sample, old, new) in SPECIAL.items():
        text = (samples / sample).read_text(encoding="utf-8")
        if old not in text:
            sys.exit(f"{sample}: no {old!r}")
        (out / "special").mkdir(parents=True, exist_ok=True)
        (out / "special" / name).write_text(text.replace(old, new, 1), encoding="utf-8")
        count += 1
    print(f"{count} candidates", file=sys.stderr)


def select(candidates, out, goldens):
    features = {}
    for g in goldens:
        doc = json.loads(Path(g).read_text(encoding="utf-8"))
        for name, r in doc["files"].items():
            own = features.setdefault(name, set())
            own.add((doc["mode"], "schema", r.get("schema_valid")))
            if doc["mode"] == "auto":
                own.add((name.split("/")[0], r.get("scenario"), r.get("accept")))
            own.update((doc["mode"], name.split("/")[0], rule) for rule in r["rules"])
    missing = set().union(*features.values())
    total = len(missing)
    size = {n: (candidates / n).stat().st_size for n in features}
    chosen = sorted(n for n in features if n.startswith("special/"))
    missing -= set().union(*(features[n] for n in chosen))
    while missing:
        best = max(sorted(features), key=lambda n: (len(features[n] & missing), -size[n]))
        chosen.append(best)
        missing -= features[best]
    shutil.rmtree(out, ignore_errors=True)
    for name in chosen:
        (out / name).parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(candidates / name, out / name)
    print(f"{len(chosen)} of {len(features)} files cover {total} features", file=sys.stderr)


def main():
    match sys.argv[1:]:
        case ["generate", samples, out]:
            generate(Path(samples), Path(out))
        case ["select", candidates, out, *goldens] if goldens:
            select(Path(candidates), Path(out), goldens)
        case _:
            sys.exit(__doc__)


if __name__ == "__main__":
    main()
