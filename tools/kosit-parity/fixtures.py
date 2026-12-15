#!/usr/bin/env python3
"""Rebuild crates/pack-de/fixtures from the pinned sources (pins.env).

Usage: python3 -I tools/kosit-parity/fixtures.py WORK_DIR FIXTURES_DIR

WORK_DIR holds the downloads (reused when present). Each source is unpacked into
its own directory under WORK_DIR and only read from there. Needs lxml.

Suites written (each a directory of FIXTURES_DIR):
  kosit-testsuite/        the XRechnung test suite instances, as published
  xrechnung-schematron/   the XRechnung Schematron's own test instances
  en16931-unit/           one file per <test> of the CEN rule unit tests
                          (testSet files), named <dir>/<file>.<n>.xml, with
                          expectations.json holding each test's own
                          success/error/warning expectations
  en16931-examples/       the CEN example invoices and, of test/testfiles, the
                          one of CEN/TC 434. The others, and issue116.xml, look
                          like samples of the Swedish body SFTI, which names no
                          licence: not copied.
"""

import hashlib
import json
import os
import re
import shutil
import sys
import tarfile
import urllib.request
import zipfile
from pathlib import Path

from lxml import etree

HERE = Path(__file__).resolve().parent
VEFA = "{http://difi.no/xsd/vefa/validator/1.0}"


def pins():
    out = {}
    for line in (HERE / "pins.env").read_text().splitlines():
        line = line.strip()
        if line and not line.startswith("#"):
            k, v = line.split("=", 1)
            out[k] = v
    return out


def fetch(url, dest, sha256=None):
    if not dest.exists():
        print(f"download {url}", file=sys.stderr)
        req = urllib.request.Request(url, headers={"User-Agent": "kosit-parity"})
        with urllib.request.urlopen(req) as r, open(dest, "wb") as f:
            shutil.copyfileobj(r, f)
    if sha256:
        got = hashlib.sha256(dest.read_bytes()).hexdigest()
        if got != sha256:
            sys.exit(f"{dest}: sha256 {got}, pinned {sha256}")
    return dest


def unpack_zip(path, dest):
    if not dest.exists():
        with zipfile.ZipFile(path) as z:
            z.extractall(dest)
    return dest


def unpack_tar(path, dest):
    if not dest.exists():
        dest.mkdir(parents=True)
        with tarfile.open(path) as t:
            t.extractall(dest, filter="data")
    (root,) = list(dest.iterdir())
    return root


def safe(name):
    return re.sub(r"[^A-Za-z0-9._-]+", "_", name)


def copy_tree(src, dst, pattern="*.[xX][mM][lL]", skip=()):
    n = 0
    for f in sorted(src.rglob(pattern)):
        if f.is_file() and f.name not in skip:
            rel = f.relative_to(src)
            out = dst / rel.parent / safe(rel.stem + ".xml")
            out.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(f, out)
            n += 1
    return n


def split_units(src_dir, dst_dir, expectations, prefix):
    n = 0
    for f in sorted(src_dir.glob("*.xml")):
        tree = etree.parse(str(f))
        root = tree.getroot()
        if root.tag != VEFA + "testSet":
            continue
        for i, test in enumerate(root.findall(VEFA + "test"), start=1):
            docs = [c for c in test if isinstance(c.tag, str) and c.tag != VEFA + "assert"]
            if len(docs) != 1:
                sys.exit(f"{f}: test {i} has {len(docs)} documents")
            doc = docs[0]
            # Detach so that lxml writes the document with its own namespaces only.
            text = etree.tostring(doc, encoding="unicode")
            fresh = etree.fromstring(text)
            etree.cleanup_namespaces(fresh)
            name = f"{safe(f.stem)}.{i}.xml"
            out = dst_dir / name
            out.parent.mkdir(parents=True, exist_ok=True)
            out.write_bytes(
                etree.tostring(fresh, xml_declaration=True, encoding="UTF-8") + b"\n"
            )
            a = test.find(VEFA + "assert")
            exp = {}
            if a is not None:
                for kind in ("success", "error", "warning"):
                    ids = [e.text.strip() for e in a.findall(VEFA + kind) if e.text]
                    if ids:
                        exp[kind] = ids
                d = a.find(VEFA + "description")
                if d is not None and d.text:
                    exp["description"] = " ".join(d.text.split())
            expectations[f"{prefix}/{name}"] = exp
            n += 1
    return n


def main():
    if len(sys.argv) != 3:
        sys.exit(__doc__)
    work, out = Path(sys.argv[1]).resolve(), Path(sys.argv[2]).resolve()
    p = pins()
    work.mkdir(parents=True, exist_ok=True)

    ts_zip = fetch(p["TESTSUITE_URL"], work / f"{p['TESTSUITE_NAME']}.zip", p["TESTSUITE_SHA256"])
    ts = unpack_zip(ts_zip, work / "src-testsuite")
    xrs_tar = fetch(
        f"https://codeload.github.com/{p['XRS_REPO']}/tar.gz/{p['XRS_COMMIT']}",
        work / f"xrechnung-schematron-{p['XRS_COMMIT']}.tar.gz",
    )
    xrs = unpack_tar(xrs_tar, work / "src-xrechnung-schematron")
    cen_tar = fetch(
        f"https://codeload.github.com/{p['CEN_REPO']}/tar.gz/{p['CEN_COMMIT']}",
        work / f"eInvoicing-EN16931-{p['CEN_COMMIT']}.tar.gz",
    )
    cen = unpack_tar(cen_tar, work / "src-en16931")

    for suite in ("kosit-testsuite", "xrechnung-schematron", "en16931-unit", "en16931-examples"):
        shutil.rmtree(out / suite, ignore_errors=True)

    counts = {}
    counts["kosit-testsuite"] = copy_tree(ts / "instances", out / "kosit-testsuite")
    counts["xrechnung-schematron"] = copy_tree(xrs / "test" / "instances", out / "xrechnung-schematron")

    exp = {}
    n = 0
    for d, prefix in (
        ("Invoice-unit-UBL", "ubl-invoice"),
        ("CreditNote-unit-UBL", "ubl-creditnote"),
        ("cii", "cii"),
    ):
        n += split_units(cen / "test" / d, out / "en16931-unit" / prefix, exp, prefix)
    counts["en16931-unit"] = n
    (out / "en16931-unit" / "expectations.json").write_text(
        json.dumps(exp, indent=1, sort_keys=True, ensure_ascii=False) + "\n"
    )

    n = copy_tree(cen / "cii" / "examples", out / "en16931-examples" / "cii")
    n += copy_tree(cen / "ubl" / "examples", out / "en16931-examples" / "ubl", skip=("issue116.xml",))
    n += copy_tree(
        cen / "test" / "testfiles", out / "en16931-examples" / "ubl-testfiles", "ubl-tc434-*.xml"
    )
    counts["en16931-examples"] = n

    for k, v in counts.items():
        print(f"{k}: {v} files", file=sys.stderr)


if __name__ == "__main__":
    main()
