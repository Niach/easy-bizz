#!/usr/bin/env python3
"""Turn KoSIT validator reports into one golden JSON file (stdout).

Usage: golden.py OUT_DIR FIXTURE_DIR SUITE MODE ENGINE ENGINE_SHA256 CONFIG CONFIG_SHA256

For each fixture FIXTURE_DIR/<dir>/<name>.xml it reads OUT_DIR/<dir>/<name>-report.xml
(the VARL report: scenario, step validity, accept/reject) and
OUT_DIR/<dir>/<name>-reportInput.xml (the raw SVRL of each Schematron step: the
id and flag of every failed assert and successful report).
"""

import json
import sys
import xml.etree.ElementTree as ET
from pathlib import Path
from urllib.parse import quote

REP = "{http://www.xoev.de/de/validator/varl/1}"
SCN = "{http://www.xoev.de/de/validator/framework/1/scenarios}"
SVRL = "{http://purl.oclc.org/dsdl/svrl}"


def verdict(report, report_input):
    if not report.exists():
        return {"error": "the KoSIT validator wrote no report"}
    root = ET.parse(report).getroot()
    out = {}
    assessment = root.find(REP + "assessment")
    out["accept"] = assessment is not None and assessment.find(REP + "accept") is not None
    matched = root.find(REP + "scenarioMatched")
    name = None
    if matched is not None:
        n = matched.find(f"{SCN}scenario/{SCN}name")
        name = n.text.strip() if n is not None and n.text else None
    out["scenario"] = name
    steps = {s.get("id"): s.get("valid") == "true" for s in root.iter(REP + "validationStepResult")}
    out["wellformed"] = steps.get("val-xml", None)
    out["schema_valid"] = steps.get("val-xsd", None)
    rules = {}
    if report_input.exists():
        for el in ET.parse(report_input).getroot().iter():
            if el.tag in (SVRL + "failed-assert", SVRL + "successful-report"):
                rid = el.get("id") or "(no id)"
                flag = el.get("flag") or ""
                rules.setdefault(rid, set()).add(flag)
    out["rules"] = {k: sorted(v) for k, v in sorted(rules.items())}
    return out


def main():
    out_dir, fix_dir = Path(sys.argv[1]), Path(sys.argv[2])
    suite, mode, engine, engine_sha, config, config_sha = sys.argv[3:9]
    files = {}
    for f in sorted(fix_dir.rglob("*.xml")):
        rel = f.relative_to(fix_dir)
        d = out_dir / rel.parent
        # KoSIT names its reports after the percent-encoded file URL.
        stem = quote(f.stem)
        if not (d / f"{stem}-report.xml").exists():
            stem = f.stem
        files[rel.as_posix()] = verdict(d / f"{stem}-report.xml", d / f"{stem}-reportInput.xml")
    doc = {
        "suite": suite,
        "mode": mode,
        "reference": {
            "engine": engine,
            "engine_sha256": engine_sha,
            "configuration": config,
            "configuration_sha256": config_sha,
        },
        "files": files,
    }
    json.dump(doc, sys.stdout, indent=1, sort_keys=False, ensure_ascii=False)
    sys.stdout.write("\n")


if __name__ == "__main__":
    main()
