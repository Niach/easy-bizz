// DSFinV-K export import: an easy-bizz intake extension, written only
// against the extension kit (easy-bizz-ext spec / host-api.json).
//
// Every ZIP in the "exports" folder is a DSFinV-K 2.3 (= 2.4) or 3.0
// export. Per daily closing (cashpointclosing.csv) it puts a z_bon with
// source_ref "<Z_KASSE_ID>/<Z_NR>" and a posting payload in accounting's
// CashClosing shape; per receipt (transactions.csv, BON_TYP "Beleg") a
// kassenbeleg with source_ref "<Z_KASSE_ID>/<Z_NR>/<BON_ID>".
// The cursor is "<modified>|<file name>" of the last export done.

// Script functions see only their parameters (no top-level variables or
// constants), so shared values are small functions.
fn folder() { "exports" }

// DSFinV-K ZAHLART_TYP values (Anhang D).
fn payment_types() {
    ["Bar", "Unbar", "Keine", "ECKarte", "Kreditkarte", "ElZahlungsdienstleister", "Guthabenkarte"]
}

// A table of the export by file name (it may sit in a subfolder), or [].
fn table(zip, entries, file) {
    for e in entries {
        if e == file || e.ends_with("/" + file) {
            return csv_parse(text_utf8(zip_read(zip, e)), #{ delimiter: ";" });
        }
    }
    []
}

fn key(r) { `${r.Z_KASSE_ID}/${r.Z_NR}` }

// Rows grouped by closing key.
fn by_closing(rows) {
    let out = #{};
    for r in rows {
        let k = key(r);
        if k in out { out[k].push(r); } else { out[k] = [r]; }
    }
    out
}

// Rows grouped by closing key + BON_ID.
fn by_receipt(rows) {
    let out = #{};
    for r in rows {
        let k = key(r) + "/" + r.BON_ID;
        if k in out { out[k].push(r); } else { out[k] = [r]; }
    }
    out
}

// The DSFinV-K ZAHLART_TYP as accounting's PaymentType (case-insensitive).
fn payment_type(t) {
    for p in payment_types() {
        if p.to_lower() == t.to_lower() { return p; }
    }
    log("warn", `unknown ZAHLART_TYP ${t}, booked as Unbar`);
    "Unbar"
}

// The kassenbeleg payment_type of a receipt's payments.
fn receipt_payment(payments) {
    if payments.len() != 1 { return "sonstige"; }
    switch payment_type(payments[0].ZAHLART_TYP) {
        "Bar" => "bar",
        "ECKarte" | "Kreditkarte" => "karte",
        "Unbar" | "ElZahlungsdienstleister" => "unbar",
        "Guthabenkarte" => "gutschein",
        _ => "sonstige"
    }
}

// try/catch is a statement in Rhai, not an expression.
fn int_or_unit(s) {
    let n = ();
    try { n = parse_int(s); } catch { }
    n
}

fn import_closing(c, cases, payments, version, export_name, export_sha) {
    // Z_NR is alphanumeric since DSFinV-K 3.0: kept as a string.
    let z_number = c.Z_NR;
    let sales = #{};
    let others = [];
    let gross_total = dec(0);
    for r in cases {
        let gross = dec(r.Z_UMS_BRUTTO);
        if r.GV_TYP == "Umsatz" {
            let k = r.UST_SCHLUESSEL;
            sales[k] = (sales[k] ?? dec(0)) + gross;
            gross_total += gross;
        } else {
            let other = #{ kind: r.GV_TYP, gross: dec_str(gross, 2) };
            let vat = int_or_unit(r.UST_SCHLUESSEL);
            if vat != () && vat != 5 && vat != 6 { other.vat_key = vat; }
            others.push(other);
        }
    }
    let sales_by_vat_rate = [];
    for k in sales.keys() {
        sales_by_vat_rate.push(#{ vat_key: parse_int(k), gross: dec_str(sales[k], 2) });
    }
    sales_by_vat_rate.sort(|a, b| a.vat_key - b.vat_key);
    let payments_by_type = [];
    let cash = dec(0);
    let card = dec(0);
    for p in payments {
        let t = payment_type(p.ZAHLART_TYP);
        let amount = dec(p.Z_ZAHLART_BETRAG);
        if t == "Bar" { cash += amount; }
        if t == "ECKarte" || t == "Kreditkarte" { card += amount; }
        let row = #{ payment_type: t, amount: dec_str(amount, 2) };
        if p.ZAHLART_NAME != "" { row.name = p.ZAHLART_NAME; }
        payments_by_type.push(row);
    }
    let date = date_parse(c.Z_BUCHUNGSTAG, "%Y-%m-%d");
    let r = intake_put(#{
        type: "z_bon",
        source_ref: key(c),
        // The closing's own rows, as exported, and where they came from.
        original: json_encode(#{
            format: "DSFinV-K",
            version: version,
            export_file: export_name,
            export_sha256: export_sha,
            cashpointclosing: c,
            businesscases: cases,
            payment: payments
        }),
        media_type: "application/json",
        filename: `z-bon_${c.Z_KASSE_ID}_${c.Z_NR}.json`,
        fields: #{
            closing_number: z_number,
            closing_date: date,
            register_id: c.Z_KASSE_ID,
            // DSFinV-K carries up to 5 decimals; money fields keep 2.
            gross_total: dec_round(gross_total, 2),
            cash_total: dec_round(cash, 2),
            card_total: dec_round(card, 2),
            dsfinvk_version: version
        },
        // accounting's CashClosing; it adds source_document (the GUID).
        posting: #{
            date: date,
            register_id: c.Z_KASSE_ID,
            z_number: z_number,
            sales_by_vat_rate: sales_by_vat_rate,
            payments_by_type: payments_by_type,
            other_business_cases: others
        }
    });
    r.outcome
}

fn import_receipt(t, payments, tse, version, export_name) {
    if t.BON_TYP != "Beleg" {
        log("info", `skipped receipt ${t.BON_ID} (${t.BON_TYP})`);
        return "skipped";
    }
    let fields = #{
        receipt_number: t.BON_NR,
        receipt_date: date_parse(t.BON_ENDE, "%Y-%m-%d"),
        gross_total: dec(t.UMS_BRUTTO),
        payment_type: receipt_payment(payments),
        register_id: t.Z_KASSE_ID
    };
    if tse.len() > 0 {
        fields.tse_transaction = tse[0].TSE_TANR;
        fields.tse_signature = tse[0].TSE_TA_SIG;
    }
    let r = intake_put(#{
        type: "kassenbeleg",
        source_ref: key(t) + "/" + t.BON_ID,
        original: json_encode(#{
            format: "DSFinV-K",
            version: version,
            export_file: export_name,
            transactions: t,
            datapayment: payments,
            transactions_tse: tse
        }),
        media_type: "application/json",
        filename: `bon_${t.Z_KASSE_ID}_${t.BON_ID}.json`,
        fields: fields,
        // Accounting books the day from the closing; this names it, so the
        // receipt is linked to the closing's postings, not booked again.
        posting: #{ register_id: t.Z_KASSE_ID, z_number: t.Z_NR }
    });
    r.outcome
}

fn import_export(name) {
    let zip = hotfolder_read(folder(), name);
    let entries = zip_list(zip).map(|e| e.name);
    let closings = table(zip, entries, "cashpointclosing.csv");
    if closings.is_empty() {
        log("warn", `${name}: no cashpointclosing.csv, not a DSFinV-K export`);
        return #{};
    }
    // 3.0 dropped Z_START_ID and added W_IDNR (DSFinV-K 3.0, Anlage 1).
    let version = if "W_IDNR" in closings[0] { "3.0" } else { "2.3" };
    let export_sha = sha256_hex(zip);
    let cases = by_closing(table(zip, entries, "businesscases.csv"));
    let payments = by_closing(table(zip, entries, "payment.csv"));
    let receipt_payments = by_receipt(table(zip, entries, "datapayment.csv"));
    let receipt_tse = by_receipt(table(zip, entries, "transactions_tse.csv"));
    let counts = #{};
    for c in closings {
        let k = key(c);
        let o = import_closing(c, cases[k] ?? [], payments[k] ?? [], version, name, export_sha);
        counts[o] = (counts[o] ?? 0) + 1;
    }
    for t in table(zip, entries, "transactions.csv") {
        let k = key(t) + "/" + t.BON_ID;
        let o = import_receipt(t, receipt_payments[k] ?? [], receipt_tse[k] ?? [], version, name);
        counts[o] = (counts[o] ?? 0) + 1;
    }
    log("info", `${name}: DSFinV-K ${version}, ${closings.len()} closings, ${counts}`);
    counts
}

fn run(ctx) {
    let after = cursor_get() ?? "";
    let files = hotfolder_list(folder()).filter(|f| f.name.to_lower().ends_with(".zip"));
    let done = 0;
    for f in files {
        let cursor = `${f.modified}|${f.name}`;
        if after != "" && cursor <= after { continue; }
        import_export(f.name);
        cursor_set(cursor);
        done += 1;
    }
    #{ exports: done }
}
