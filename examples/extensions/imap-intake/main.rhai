// Invoices from a mailbox: every XML and PDF attachment becomes an
// Eingangsrechnung. The host validates XML invoices and files what it can
// assign; everything else waits in the inbox for a person.

// How far the first run looks back.
fn first_days() { 90 }

// What a person should look at in their mail program.
fn skipped(what, why) {
    let text = switch why {
        "too_large" => "zu groß",
        "too_many" => "zu viele Anhänge in einer E-Mail",
        "unreadable" => "nicht lesbar",
        "wrong_content" => "weder XML noch PDF, obwohl der Name es sagt",
        _ => why
    };
    log("warn", `Nicht übernommen: ${what} (${text}). Bitte im E-Mail-Programm ansehen.`);
}

fn import_message(m, counts) {
    let mail = `E-Mail "${m.subject}"`;
    if m.date != () {
        let d = m.date;
        mail += ` vom ${d.sub_string(8, 2)}.${d.sub_string(5, 2)}.${d.sub_string(0, 4)}`;
    }
    if m.skipped != () {
        skipped(mail, m.skipped);
        counts.skipped += 1;
        return counts;
    }
    for a in m.attachments {
        if a.skipped != () {
            skipped(`${a.filename} aus ${mail}`, a.skipped);
            counts.skipped += 1;
            continue;
        }
        let r = intake_put(#{
            type: "eingangsrechnung",
            // Account and folder, UIDVALIDITY, UID, and the attachment by its
            // content: the same mail is never imported twice.
            source_ref: `${m.id}/${sha256_hex(a.bytes).sub_string(0, 32)}`,
            original: a.bytes,
            media_type: a.media_type,
            filename: a.filename
        });
        if r.outcome == "rejected" {
            // XML that is no invoice, e.g. a report of a mail server.
            log("info", `${a.filename} aus ${mail} ist keine E-Rechnung: ${r.reason}`);
        }
        counts[r.outcome] = (counts[r.outcome] ?? 0) + 1;
    }
    counts
}

fn run(ctx) {
    let username = credential("username");
    let password = credential("password");
    let start = date_add_days(ctx.now.sub_string(0, 10), -first_days());
    let after = cursor_get();
    let counts = #{ skipped: 0 };
    loop {
        let r = imap_fetch(#{
            mailbox: "invoices",
            username: username,
            password: password,
            after: after,
            start_date: start
        });
        for m in r.messages {
            counts = import_message(m, counts);
        }
        after = r.cursor;
        cursor_set(after);
        if !r.more {
            if r.pending > 0 {
                log("info", `${r.pending} E-Mails warten auf den nächsten Lauf.`);
            }
            break;
        }
    }
    counts
}
