#!/usr/bin/env python3
"""Writes the synthetic exports in fixtures/hotfolder/exports/.

The two exports of ../dsfinvk-import (its generator is reused), and next to
them what a real folder holds as well: an export of a till that writes its
tables into a subfolder and leaves out Z_BUCHUNGSTAG, a ZIP that is no export
and a damaged one. Run it from anywhere:

    python3 -I make_fixtures.py
"""

import importlib.util
import json
import pathlib
import zipfile

HERE = pathlib.Path(__file__).resolve().parent
OUT = HERE / "fixtures" / "hotfolder" / "exports"

spec = importlib.util.spec_from_file_location(
    "dsfinvk", HERE.parent / "dsfinvk-import" / "make_fixtures.py")
dsfinvk = importlib.util.module_from_spec(spec)
spec.loader.exec_module(dsfinvk)
dsfinvk.OUT = OUT

refs = []
for version, filename, taxonomy, closings in dsfinvk.EXPORTS:
    refs += dsfinvk.build(version, filename, taxonomy, closings)
refs = [r for r in refs if r.count("/") == 1]


def zipped(name, files):
    with zipfile.ZipFile(OUT / name, "w", zipfile.ZIP_DEFLATED) as zf:
        for path, data in files:
            info = zipfile.ZipInfo(path, date_time=(2026, 11, 6, 6, 0, 0))
            info.compress_type = zipfile.ZIP_DEFLATED
            zf.writestr(info, data)


def rows(*lines):
    return ("\r\n".join(lines) + "\r\n").encode("cp1252")


KEY = "Z_KASSE_ID;Z_ERSTELLUNG;Z_NR"
DAY = '"KASSE-02";"2026-11-05T18:30:00+01:00";88'
zipped("kasse2.zip", [
    ("Export/cashpointclosing.csv", rows(
        KEY + ";Z_BUCHUNGSTAG;NAME;Z_SE_ZAHLUNGEN", DAY + ';;"Müller Moden";42,00')),
    ("Export/businesscases.csv", rows(
        KEY + ";GV_TYP;GV_NAME;AGENTUR_ID;UST_SCHLUESSEL;Z_UMS_BRUTTO;Z_UMS_NETTO;Z_UST",
        DAY + ';"Umsatz";"";0;1;50,00000;42,01681;7,98319',
        DAY + ';"Rabatt";"";0;1;-8,00000;-6,72269;-1,27731')),
    ("Export/payment.csv", rows(
        KEY + ";ZAHLART_TYP;ZAHLART_NAME;Z_ZAHLART_BETRAG", DAY + ';"BAR";"Bar";42,00')),
])
refs.append("KASSE-02/88")
zipped("bilder.zip", [("bild.txt", b"kein Export")])
(OUT / "kaputt.zip").write_bytes(b"PK\x03\x04 abgebrochen")

expected = {
    "puts": len(refs),
    "filed": len(refs),
    "inbox": 0,
    "rejected": 0,
    "postings": len(refs),
    "source_refs": sorted(refs),
    "logs_contain": ["bilder.zip: Das ist kein", "kaputt.zip: Die Datei ist beschädigt"],
}
(HERE / "fixtures" / "expected.json").write_text(
    json.dumps(expected, indent=2, ensure_ascii=False) + "\n")
(HERE / "fixtures" / "context.json").write_text('{\n  "now": "2026-11-06T06:00:00Z"\n}\n')
print(f"{len(refs)} closings in {OUT}")
