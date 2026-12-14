#!/usr/bin/env python3
"""Writes the synthetic DSFinV-K exports in fixtures/hotfolder/exports/.

Everything here is invented: a fictional shop ("Muster Moden GmbH"), one
register (KASSE-01), a few receipts a day. Column names, order, file names
and the CSV format follow the public DSFinV-K table specification of the
Bundeszentralamt für Steuern (index.xml of DSFinV-K 2.4 = 2.3 in content,
and of DSFinV-K 3.0), see README.md for the sources. Run it from anywhere:

    python3 -I make_fixtures.py

The ZIPs are deterministic (fixed entry dates), so re-running it changes
nothing unless the data below changes.
"""

import hashlib
import base64
import json
import pathlib
import zipfile
from decimal import Decimal, ROUND_HALF_UP

HERE = pathlib.Path(__file__).resolve().parent
OUT = HERE / "fixtures" / "hotfolder" / "exports"

RATES = {1: Decimal("19"), 2: Decimal("7"), 5: Decimal("0")}
VAT_TEXT = {1: "Regelsteuersatz", 2: "Ermäßigter Steuersatz", 5: "Nicht steuerbar"}

KEY = ["Z_KASSE_ID", "Z_ERSTELLUNG", "Z_NR"]

COLUMNS = {
    "2.3": {
        "cashpointclosing.csv": ("Stamm_Abschluss", KEY + [
            "Z_BUCHUNGSTAG", "TAXONOMIE_VERSION", "Z_START_ID", "Z_ENDE_ID", "NAME",
            "STRASSE", "PLZ", "ORT", "LAND", "STNR", "USTID", "Z_SE_ZAHLUNGEN",
            "Z_SE_BARZAHLUNGEN"]),
        "vat.csv": ("Stamm_USt", KEY + ["UST_SCHLUESSEL", "UST_SATZ", "UST_BESCHR"]),
        "businesscases.csv": ("Z_GV_Typ", KEY + [
            "GV_TYP", "GV_NAME", "AGENTUR_ID", "UST_SCHLUESSEL", "Z_UMS_BRUTTO",
            "Z_UMS_NETTO", "Z_UST"]),
        "payment.csv": ("Z_Zahlart", KEY + ["ZAHLART_TYP", "ZAHLART_NAME", "Z_ZAHLART_BETRAG"]),
        "transactions.csv": ("Bonkopf", KEY + [
            "BON_ID", "BON_NR", "BON_TYP", "BON_NAME", "TERMINAL_ID", "BON_STORNO",
            "BON_START", "BON_ENDE", "BEDIENER_ID", "BEDIENER_NAME", "UMS_BRUTTO",
            "KUNDE_NAME", "KUNDE_ID", "KUNDE_TYP", "KUNDE_STRASSE", "KUNDE_PLZ",
            "KUNDE_ORT", "KUNDE_LAND", "KUNDE_USTID", "BON_NOTIZ"]),
        "datapayment.csv": ("Bonkopf_Zahlarten", KEY + [
            "BON_ID", "ZAHLART_TYP", "ZAHLART_NAME", "ZAHLWAEH_CODE", "ZAHLWAEH_BETRAG",
            "BASISWAEH_BETRAG"]),
        "transactions_tse.csv": ("TSE_Transaktionen", KEY + [
            "BON_ID", "TSE_ID", "TSE_TANR", "TSE_TA_START", "TSE_TA_ENDE",
            "TSE_TA_VORGANGSART", "TSE_TA_SIGZ", "TSE_TA_SIG", "TSE_TA_FEHLER",
            "TSE_VORGANGSDATEN"]),
    },
}
# DSFinV-K 3.0: Z_START_ID/Z_ENDE_ID gone, W_IDNR after USTID; Bonkopf gains
# ABRECHNUNGSKREIS after BON_NAME and KUNDE_W_IDNR after KUNDE_USTID.
v3 = {k: (n, list(c)) for k, (n, c) in COLUMNS["2.3"].items()}
cpc = v3["cashpointclosing.csv"][1]
cpc.remove("Z_START_ID")
cpc.remove("Z_ENDE_ID")
cpc.insert(cpc.index("USTID") + 1, "W_IDNR")
bk = v3["transactions.csv"][1]
bk.insert(bk.index("BON_NAME") + 1, "ABRECHNUNGSKREIS")
bk.insert(bk.index("KUNDE_USTID") + 1, "KUNDE_W_IDNR")
COLUMNS["3.0"] = v3

NUMERIC = {
    "Z_NR": 0, "Z_SE_ZAHLUNGEN": 2, "Z_SE_BARZAHLUNGEN": 2, "UST_SCHLUESSEL": 0,
    "UST_SATZ": 2, "AGENTUR_ID": 0, "Z_UMS_BRUTTO": 5, "Z_UMS_NETTO": 5, "Z_UST": 5,
    "Z_ZAHLART_BETRAG": 2, "BON_NR": 0, "UMS_BRUTTO": 2, "ZAHLWAEH_BETRAG": 2,
    "BASISWAEH_BETRAG": 2, "TSE_ID": 0, "TSE_TANR": 0, "TSE_TA_SIGZ": 0,
}
# In 3.0 these keys are AlphaNumeric.
ALNUM_3 = {"Z_NR", "BON_NR", "AGENTUR_ID", "TSE_ID"}

SHOP = {
    "NAME": "Muster Moden GmbH", "STRASSE": "Beispielweg 1", "PLZ": "12345",
    "ORT": "Musterstadt", "LAND": "DEU", "STNR": "000/000/00000",
    "USTID": "DE999999999", "W_IDNR": "",
}


def money(d):
    return Decimal(d).quantize(Decimal("0.01"), ROUND_HALF_UP)


# (Z_NR, Buchungstag, Z_ERSTELLUNG, receipts, other business cases)
# receipt: (BON_ID, BON_NR, BON_TYP, start, end, {vat key: gross}, [(ZAHLART_TYP, name, amount)])
EXPORTS = [
    ("2.3", "dsfinvk_KASSE-01_2026-11-02_2026-11-03.zip", "2.3", [
        (413, "2026-11-02", "2026-11-02T19:02:41+01:00", [
            ("413-1", 1, "Beleg", "2026-11-02T10:04:11", "2026-11-02T10:05:02",
             {1: "59.90"}, [("Bar", "Bargeld", "59.90")]),
            ("413-2", 2, "Beleg", "2026-11-02T13:31:40", "2026-11-02T13:33:12",
             {1: "129.00", 2: "14.80"}, [("ECKarte", "girocard", "143.80")]),
            ("413-3", 3, "Beleg", "2026-11-02T17:45:03", "2026-11-02T17:46:20",
             {1: "24.95"}, [("Kreditkarte", "Visa/Mastercard", "24.95")]),
        ], []),
        (414, "2026-11-03", "2026-11-03T19:01:05+01:00", [
            ("414-1", 4, "Beleg", "2026-11-03T09:58:00", "2026-11-03T09:59:31",
             {1: "89.00"}, [("Bar", "Bargeld", "50.00"), ("ECKarte", "girocard", "39.00")]),
            ("414-2", 5, "AVTraining", "2026-11-03T11:00:00", "2026-11-03T11:00:40",
             {1: "10.00"}, [("Bar", "Bargeld", "10.00")]),
            ("414-3", 6, "Beleg", "2026-11-03T15:12:09", "2026-11-03T15:13:44",
             {2: "7.40"}, [("Bar", "Bargeld", "7.40")]),
        ], [("Geldtransit", "Bank", None, "-100.00")]),
    ]),
    ("3.0", "dsfinvk_KASSE-01_2026-11-04.zip", "3.0.0", [
        (415, "2026-11-04", "2026-11-04T19:03:59+01:00", [
            ("415-1", 7, "Beleg", "2026-11-04T10:20:15", "2026-11-04T10:21:48",
             {1: "199.00"}, [("ECKarte", "girocard", "199.00")]),
            ("415-2", 8, "Beleg", "2026-11-04T14:02:33", "2026-11-04T14:03:10",
             {1: "39.90", 2: "3.70"}, [("Bar", "Bargeld", "43.60")]),
            ("415-3", 9, "Beleg", "2026-11-04T16:40:00", "2026-11-04T16:41:05",
             {1: "15.00"}, [("ElZahlungsdienstleister", "PayPal", "15.00")]),
        ], [("Privatentnahme", "Privatentnahme", None, "-50.00")]),
    ]),
]


def fmt(col, value, version):
    if value is None or value == "":
        return ""
    if col in NUMERIC and not (version == "3.0" and col in ALNUM_3):
        places = NUMERIC[col]
        if places == 0:
            return str(value)
        q = Decimal(value).quantize(Decimal(1).scaleb(-places), ROUND_HALF_UP)
        return str(q).replace(".", ",")
    return '"' + str(value).replace('"', '""') + '"'


def csv(cols, rows, version):
    out = [";".join(cols)]
    for r in rows:
        out.append(";".join(fmt(c, r.get(c), version) for c in cols))
    return ("\r\n".join(out) + "\r\n").encode("utf-8")


def index_xml(version, tables):
    t = []
    for url, (name, cols) in tables.items():
        vc = []
        for c in cols:
            if c in NUMERIC and not (version == "3.0" and c in ALNUM_3):
                p = NUMERIC[c]
                ty = "<Numeric />" if p == 0 else f"<Numeric><Accuracy>{p}</Accuracy></Numeric>"
            else:
                ty = "<AlphaNumeric /><MaxLength>255</MaxLength>"
            vc.append(f"        <VariableColumn><Name>{c}</Name>{ty}</VariableColumn>")
        t.append(
            "    <Table>\n"
            f"      <URL>{url}</URL>\n      <Name>{name}</Name>\n      <Description>{url}</Description>\n"
            "      <UTF8 />\n      <DecimalSymbol>,</DecimalSymbol>\n      <DigitGroupingSymbol>.</DigitGroupingSymbol>\n"
            "      <Range><From>2</From></Range>\n      <VariableLength>\n"
            "        <ColumnDelimiter>;</ColumnDelimiter>\n        <RecordDelimiter>&#xD;&#xA;</RecordDelimiter>\n"
            "        <TextEncapsulator>\"</TextEncapsulator>\n" + "\n".join(vc) + "\n      </VariableLength>\n    </Table>"
        )
    return ("﻿<?xml version=\"1.0\" encoding=\"utf-8\"?>\n"
            "<!DOCTYPE DataSet SYSTEM \"gdpdu-01-09-2004.dtd\">\n<DataSet>\n  <Version>1.0</Version>\n"
            "  <DataSupplier><Name>Muster Moden GmbH (synthetic)</Name><Location>Musterstadt</Location>"
            f"<Comment>Synthetic DSFinV-K {version} test export, easy-bizz</Comment></DataSupplier>\n"
            "  <Media>\n    <Name>CD Nummer 1</Name>\n" + "\n".join(t) + "\n  </Media>\n</DataSet>\n").encode("utf-8")


def signature(*parts):
    return base64.b64encode(hashlib.sha256("|".join(parts).encode()).digest() * 2).decode()


def build(version, filename, taxonomy, closings):
    cols = COLUMNS[version]
    rows = {k: [] for k in cols}
    expected = []
    tanr = 1000 + closings[0][0] * 10
    for z, day, created, receipts, others in closings:
        key = {"Z_KASSE_ID": "KASSE-01", "Z_ERSTELLUNG": created, "Z_NR": z}
        sales = {}
        pay = {}
        for bon_id, bon_nr, typ, start, end, lines, payments in receipts:
            gross = money(sum(Decimal(v) for v in lines.values()))
            assert gross == money(sum(Decimal(p[2]) for p in payments)), bon_id
            tanr += 1
            rows["transactions.csv"].append({**key, "BON_ID": bon_id, "BON_NR": bon_nr, "BON_TYP": typ,
                                             "BON_NAME": "", "ABRECHNUNGSKREIS": "", "TERMINAL_ID": "T1",
                                             "BON_STORNO": "0", "BON_START": start, "BON_ENDE": end,
                                             "BEDIENER_ID": "B1", "BEDIENER_NAME": "Kasse 1",
                                             "UMS_BRUTTO": gross})
            for typ_, name, amount in payments:
                rows["datapayment.csv"].append({**key, "BON_ID": bon_id, "ZAHLART_TYP": typ_,
                                                "ZAHLART_NAME": name, "ZAHLWAEH_CODE": "EUR",
                                                "ZAHLWAEH_BETRAG": amount, "BASISWAEH_BETRAG": amount})
            rows["transactions_tse.csv"].append({
                **key, "BON_ID": bon_id, "TSE_ID": 1, "TSE_TANR": tanr,
                "TSE_TA_START": start + ".000Z", "TSE_TA_ENDE": end + ".000Z",
                "TSE_TA_VORGANGSART": "Kassenbeleg-V1" if version == "2.3" else "Kassenbeleg-V2",
                "TSE_TA_SIGZ": tanr * 2, "TSE_TA_SIG": signature(bon_id, str(tanr)),
                "TSE_TA_FEHLER": "", "TSE_VORGANGSDATEN": f"Beleg^{gross}_0.00_0.00_0.00_0.00^{gross}:{payments[0][0]}"})
            if typ != "Beleg":
                continue  # only Beleg records are aggregated into the closing (DSFinV-K Tz. 4.1)
            for k, v in lines.items():
                sales[k] = sales.get(k, Decimal(0)) + Decimal(v)
            for typ_, name, amount in payments:
                pay[(typ_, name)] = pay.get((typ_, name), Decimal(0)) + Decimal(amount)
        for kind, name, vat, amount in others:
            pay[("Bar", "Bargeld")] = pay.get(("Bar", "Bargeld"), Decimal(0)) + Decimal(amount)
        for k in sorted(RATES):
            rows["vat.csv"].append({**key, "UST_SCHLUESSEL": k, "UST_SATZ": RATES[k], "UST_BESCHR": VAT_TEXT[k]})
        for k in sorted(sales):
            g = money(sales[k])
            net = money(g / (1 + RATES[k] / 100))
            rows["businesscases.csv"].append({**key, "GV_TYP": "Umsatz", "GV_NAME": "", "AGENTUR_ID": 0,
                                              "UST_SCHLUESSEL": k, "Z_UMS_BRUTTO": g, "Z_UMS_NETTO": net,
                                              "Z_UST": g - net})
        for kind, name, vat, amount in others:
            rows["businesscases.csv"].append({**key, "GV_TYP": kind, "GV_NAME": name, "AGENTUR_ID": 0,
                                              "UST_SCHLUESSEL": 5, "Z_UMS_BRUTTO": amount,
                                              "Z_UMS_NETTO": amount, "Z_UST": "0"})
        for (typ_, name), amount in sorted(pay.items()):
            rows["payment.csv"].append({**key, "ZAHLART_TYP": typ_, "ZAHLART_NAME": name,
                                        "Z_ZAHLART_BETRAG": money(amount)})
        total = money(sum(pay.values()))
        cash = money(sum(v for (t, _), v in pay.items() if t == "Bar"))
        first = [r for r in receipts][0][0]
        last = [r for r in receipts][-1][0]
        rows["cashpointclosing.csv"].append({**key, **SHOP, "Z_BUCHUNGSTAG": day, "TAXONOMIE_VERSION": taxonomy,
                                             "Z_START_ID": first, "Z_ENDE_ID": last,
                                             "Z_SE_ZAHLUNGEN": total, "Z_SE_BARZAHLUNGEN": cash})
        expected.append(f"KASSE-01/{z}")
        expected += [f"KASSE-01/{z}/{r[0]}" for r in receipts if r[2] == "Beleg"]
    OUT.mkdir(parents=True, exist_ok=True)
    with zipfile.ZipFile(OUT / filename, "w", zipfile.ZIP_DEFLATED) as zf:
        def add(name, data):
            info = zipfile.ZipInfo(name, date_time=(2026, 11, 5, 6, 0, 0))
            info.compress_type = zipfile.ZIP_DEFLATED
            zf.writestr(info, data)
        add("index.xml", index_xml(version, cols))
        for url, (_, c) in cols.items():
            add(url, csv(c, rows[url], version))
    return expected


if __name__ == "__main__":
    refs = []
    for version, filename, taxonomy, closings in EXPORTS:
        refs += build(version, filename, taxonomy, closings)
    closings = sum(len(c) for _, _, _, c in EXPORTS)
    expected = {
        "puts": len(refs),
        "filed": len(refs),
        "inbox": 0,
        "rejected": 0,
        "postings": len(refs),
        "source_refs": sorted(refs),
        "logs_contain": ["skipped receipt 414-2 (AVTraining)"],
    }
    (HERE / "fixtures" / "expected.json").write_text(json.dumps(expected, indent=2) + "\n")
    print(f"{len(refs)} items ({closings} closings) in {OUT}")
