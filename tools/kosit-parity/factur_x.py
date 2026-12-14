#!/usr/bin/env python3
"""Add the Factur-X / ZUGFeRD profiles to a copy of the KoSIT configuration.

Usage: python3 -I tools/kosit-parity/factur_x.py REPO OFFICIAL

KoSIT publishes no configuration for ZUGFeRD, so the reference verdicts come from
the real KoSIT validator (Saxon-HE, Xerces) running the official Factur-X XSDs and
compiled Schematron of OFFICIAL (<profile>/xsd, <profile>/xsl, from the pinned
release archive), copied to REPO/harness/factur-x. REPO is a copy of the official XRechnung
configuration with harness/ in it. Written to REPO:

  scenarios-auto.xml                    the official XRechnung scenarios plus one
                                        per Factur-X profile, which take the plain
                                        EN 16931 CII identifier from "EN16931 (CII)"
  scenarios-factur-x-<profile>-rules.xml  the profile's Schematron alone, chosen by
                                        the root element, permissive schema
"""

import re
import shutil
import sys
from pathlib import Path

PROFILES = {
    "basic": [
        "urn:cen.eu:en16931:2017#compliant#urn:factur-x.eu:1p0:basic",
        "urn:cen.eu:en16931:2017#compliant#urn:zugferd.de:2p0:basic",
    ],
    "en16931": ["urn:cen.eu:en16931:2017"],
    "extended": [
        "urn:cen.eu:en16931:2017#conformant#urn:factur-x.eu:1p0:extended",
        "urn:cen.eu:en16931:2017#conformant#urn:zugferd.de:2p0:extended",
    ],
}

ID = (
    "rsm:ExchangedDocumentContext/ram:GuidelineSpecifiedDocumentContextParameter"
    "/ram:ID/text()"
)

SCENARIO = """  <scenario>
    <name>{name}</name>
    <description><p>Parity harness.</p></description>
    <namespace prefix="rsm">urn:un:unece:uncefact:data:standard:CrossIndustryInvoice:100</namespace>
    <namespace prefix="ram">urn:un:unece:uncefact:data:standard:ReusableAggregateBusinessInformationEntity:100</namespace>
    <namespace prefix="rep">http://www.xoev.de/de/validator/varl/1</namespace>
    <match>{match}</match>
    <validateWithXmlSchema><resource><name>schema</name><location>{xsd}</location></resource></validateWithXmlSchema>
    <validateWithSchematron><resource><name>Factur-X Schematron</name><location>{xslt}</location></resource></validateWithSchematron>
    <createReport><resource><name>Validation report</name><location>resources/xrechnung-report.xsl</location></resource></createReport>
    <acceptMatch>/rep:report/rep:assessment[1]/rep:accept[1]</acceptMatch>
  </scenario>
"""


def main():
    if len(sys.argv) != 3:
        sys.exit(__doc__)
    repo, official_dir = Path(sys.argv[1]), Path(sys.argv[2])
    dest = repo / "harness" / "factur-x"
    shutil.rmtree(dest, ignore_errors=True)
    shutil.copytree(official_dir, dest)

    official = (repo / "scenarios.xml").read_text(encoding="utf-8")
    # The Factur-X EN 16931 profile has the identifier of the scenario "EN16931 (CII)".
    cut, n = re.subn(
        r"  <scenario>\s*<name>EN16931 \(CII\)</name>.*?</scenario>\n",
        "",
        official,
        flags=re.S,
    )
    if n != 1:
        sys.exit("scenarios.xml: no scenario EN16931 (CII)")
    head = official[: official.index("  <scenario>")]
    tail = official[official.index("  <noScenarioReport>") :]

    auto = []
    for profile, ids in PROFILES.items():
        base = f"harness/factur-x/{profile}"
        (xsd,) = (dest / profile / "xsd").glob(f"Factur-X_*_{profile.upper()}.xsd")
        (xslt,) = (dest / profile / "xsl").glob("*.xslt")
        xslt = f"{base}/xsl/{xslt.name}"
        name = f"Factur-X {profile.upper()}"
        match = " or ".join(f"{ID} = '{i}'" for i in ids)
        auto.append(
            SCENARIO.format(
                name=name,
                match=f"exists(/rsm:CrossIndustryInvoice[{match}])",
                xsd=f"{base}/xsd/{xsd.name}",
                xslt=xslt,
            )
        )
        rules = SCENARIO.format(
            name=f"{name} rules harness",
            match="exists(/rsm:CrossIndustryInvoice)",
            xsd="harness/xsd/permissive-cii.xsd",
            xslt=xslt,
        )
        (repo / f"scenarios-factur-x-{profile}-rules.xml").write_text(
            head + rules + tail, encoding="utf-8"
        )
    at = cut.index("  <noScenarioReport>")
    (repo / "scenarios-auto.xml").write_text(
        cut[:at] + "".join(auto) + cut[at:], encoding="utf-8"
    )


if __name__ == "__main__":
    main()
