// Pages through GET /v1/closings?after=<cursor>; the cursor moves after a
// whole page, so a crash mid-page replays the page (idempotent).
fn run(ctx) {
    let token = credential("api_token");
    let after = cursor_get() ?? "";
    let n = 0;
    loop {
        let r = http_fetch(#{
            url: "https://api.pos.example/v1/closings?after=" + after,
            headers: #{ authorization: "Bearer " + token, accept: "application/json" }
        });
        if r.status != 200 { throw #{ kind: "http", message: `status ${r.status}` }; }
        let page = json_parse(r.text);
        if page.closings.is_empty() { break; }
        for c in page.closings {
            intake_put(#{
                type: "z_bon",
                source_ref: `${c.register}/${c.z}`,
                original: json_encode(c),
                media_type: "application/json",
                fields: #{ closing_number: c.z, closing_date: c.day, register_id: c.register, gross_total: dec(c.gross) },
                posting: #{ date: c.day, register_id: c.register, z_number: c.z,
                            sales_by_vat_rate: [#{ vat_key: 1, gross: c.gross }],
                            payments_by_type: [#{ payment_type: "Bar", amount: c.gross }] }
            });
            n += 1;
        }
        after = page.next;
        cursor_set(after);
    }
    #{ puts: n }
}
