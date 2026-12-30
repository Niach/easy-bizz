// Daily closings of a till, from the DSFinV-K exports (2.3 to 3.0) in a
// folder. Only the three closing tables are read: no single receipts, so no
// data about customers or staff.
//
// Per closing one z_bon with source_ref "<Z_KASSE_ID>/<Z_NR>". Its original
// holds the rows of the export and, as "closing", what accounting books
// (its CashClosing).
//
// The cursor lists the files done, by name, size and time. Exports are often
// copied into the folder later with their old date, so "newer than the last
// one" would miss some.

fn folder() { "exports" }

fn payment_types() {
    ["Bar", "Unbar", "Keine", "ECKarte", "Kreditkarte", "ElZahlungsdienstleister", "Guthabenkarte"]
}

// What a person should know about a file or a closing.
fn left_out(what, why) {
    log("warn", `Nicht übernommen: ${what}: ${why}`);
}

fn amount(s) {
    if s == () || s == "" { dec(0) } else { dec(s) }
}

// Older tills write Windows-1252 although the standard says UTF-8.
fn text(bytes) {
    let t = ();
    try { t = text_utf8(bytes); } catch { }
    if t == () { t = text_latin1(bytes); }
    t
}

// A table next to `closings` (the path of cashpointclosing.csv); () if the
// export does not have it.
fn table(zip, entries, closings, file) {
    let path = closings.sub_string(0, closings.len() - "cashpointclosing.csv".len()) + file;
    for e in entries {
        if e.to_lower() == path.to_lower() {
            return csv_parse(text(zip_read(zip, e)), #{ delimiter: ";" });
        }
    }
    ()
}

fn key(r) { `${r.Z_KASSE_ID}/${r.Z_NR}` }

fn by_closing(rows) {
    let out = #{};
    for r in rows {
        let k = key(r);
        if k in out { out[k].push(r); } else { out[k] = [r]; }
    }
    out
}

// An unknown kind of payment is one accounting asks about.
fn payment_type(t) {
    for p in payment_types() {
        if p.to_lower() == t.to_lower() { return p; }
    }
    "Unbar"
}

// The business day; the register leaves it out if it is the day the closing
// was made.
fn day_of(c) {
    let day = c.Z_BUCHUNGSTAG ?? "";
    if day == "" { day = c.Z_ERSTELLUNG; }
    date_parse(day, "%Y-%m-%d")
}

fn german_date(d) { date_format(d, "%d.%m.%Y") }

// GV_NAME is free text of the shop and can name a person.
fn without_names(cases) {
    let out = [];
    for r in cases {
        let row = r;
        row.remove("GV_NAME");
        out.push(row);
    }
    out
}

fn import_closing(c, cases, payments, version) {
    let date = day_of(c);
    let sales = #{};
    let others = #{};
    let takings = dec(0);
    for r in cases {
        let gross = amount(r.Z_UMS_BRUTTO);
        let vat = r.UST_SCHLUESSEL ?? "";
        // Discounts and surcharges change the takings, at their VAT rate.
        if (r.GV_TYP == "Umsatz" || r.GV_TYP == "Rabatt" || r.GV_TYP == "Aufschlag") && vat != "" {
            sales[vat] = (sales[vat] ?? dec(0)) + gross;
            takings += gross;
        } else {
            // 5: not taxable.
            if vat == "5" { vat = ""; }
            let k = `${r.GV_TYP}/${vat}`;
            if k in others {
                others[k].gross += gross;
            } else {
                others[k] = #{ kind: r.GV_TYP, vat: vat, gross: gross };
            }
        }
    }
    let sales_by_vat_rate = [];
    for k in sales.keys() {
        sales_by_vat_rate.push(#{ vat_key: parse_int(k), gross: dec_str(sales[k], 2) });
    }
    sales_by_vat_rate.sort(|a, b| a.vat_key - b.vat_key);
    let other_business_cases = [];
    for o in others.values() {
        let row = #{ kind: o.kind, gross: dec_str(o.gross, 2) };
        if o.vat != "" { row.vat_key = parse_int(o.vat); }
        other_business_cases.push(row);
    }
    let payments_by_type = [];
    let paid = dec(0);
    let cash = dec(0);
    let card = dec(0);
    for p in payments {
        let t = payment_type(p.ZAHLART_TYP);
        let a = amount(p.Z_ZAHLART_BETRAG);
        paid += a;
        if t == "Bar" { cash += a; }
        if t == "ECKarte" || t == "Kreditkarte" { card += a; }
        let row = #{ payment_type: t, amount: dec_str(a, 2) };
        if (p.ZAHLART_NAME ?? "") != "" { row.name = p.ZAHLART_NAME; }
        payments_by_type.push(row);
    }
    // The register's own total: rows are missing if it says otherwise.
    if cases.is_empty() && payments.is_empty() && amount(c.Z_SE_ZAHLUNGEN) != dec(0) {
        throw "incomplete";
    }
    let closing = #{
        date: date,
        register_id: c.Z_KASSE_ID,
        z_number: c.Z_NR,
        sales_by_vat_rate: sales_by_vat_rate,
        payments_by_type: payments_by_type,
        other_business_cases: other_business_cases
    };
    let r = intake_put(#{
        type: "z_bon",
        source_ref: key(c),
        original: json_encode(#{
            format: "DSFinV-K",
            version: version,
            closing: closing,
            cashpointclosing: c,
            businesscases: without_names(cases),
            payment: payments
        }),
        media_type: "application/json",
        filename: `tagesabschluss_${c.Z_KASSE_ID}_${c.Z_NR}.json`,
        fields: #{
            closing_number: c.Z_NR,
            closing_date: date,
            register_id: c.Z_KASSE_ID,
            gross_total: dec_round(takings, 2),
            cash_total: dec_round(cash, 2),
            card_total: dec_round(card, 2),
            dsfinvk_version: version
        },
        posting: closing
    });
    if r.outcome == "rejected" { left_out(`Abschluss ${c.Z_NR} vom ${german_date(date)}`, r.reason); }
}

// Whether the file is done; false: again the next time.
fn import_export(name, from) {
    let zip = ();
    let entries = [];
    try {
        zip = hotfolder_read(folder(), name);
        entries = zip_list(zip).map(|e| e.name);
    } catch (err) {
        // Still being written, or locked by another program.
        if type_of(err) == "map" && err.kind == "host" { return false; }
        left_out(name, "Die Datei ist beschädigt oder zu groß. Bitte an der Kasse noch einmal exportieren.");
        return true;
    }
    let exports = entries.filter(|e| {
        let e = e.to_lower();
        e == "cashpointclosing.csv" || e.ends_with("/cashpointclosing.csv")
    });
    if exports.is_empty() {
        left_out(name, "Das ist kein DSFinV-K-Export einer Kasse.");
        return true;
    }
    for path in exports {
        let closings = ();
        let cases = ();
        let payments = ();
        try {
            closings = table(zip, entries, path, "cashpointclosing.csv");
            cases = table(zip, entries, path, "businesscases.csv");
            payments = table(zip, entries, path, "payment.csv");
        } catch { }
        if closings == () || cases == () || payments == () {
            left_out(name, "Der Export ist unvollständig oder beschädigt. Bitte an der Kasse noch einmal exportieren.");
            continue;
        }
        if closings.is_empty() { continue; }
        // 3.0 added W_IDNR.
        let version = if "W_IDNR" in closings[0] { "3.0" } else { "2.3" };
        cases = by_closing(cases);
        payments = by_closing(payments);
        for c in closings {
            let k = key(c);
            let e = ();
            try {
                if from == () || day_of(c) >= from {
                    import_closing(c, cases[k] ?? [], payments[k] ?? [], version);
                }
            } catch (err) {
                e = err;
            }
            if e != () {
                // What the host refuses is no fault of the file.
                if type_of(e) == "map" && e.kind == "host" { throw e; }
                left_out(`Abschluss ${c.Z_NR} aus ${name}`, "Die Angaben sind unvollständig oder nicht lesbar.");
            }
        }
    }
    true
}

fn run(ctx) {
    let done = json_parse(cursor_get() ?? "[]");
    let files = hotfolder_list(folder()).filter(|f| f.name.to_lower().ends_with(".zip"));
    let marks = files.map(|f| `${f.name}|${f.size}|${f.modified}`);
    // Files that are gone are forgotten.
    done = done.filter(|d| marks.contains(d));
    let read = 0;
    for i in 0..files.len() {
        if done.contains(marks[i]) { continue; }
        if !import_export(files[i].name, ctx.from) { continue; }
        done.push(marks[i]);
        cursor_set(json_encode(done));
        read += 1;
    }
    #{ exports: read }
}
