# Kasse (DSFinV-K)

`easybizz.intake.till` takes over the daily closings of a till from the
DSFinV-K exports (2.3 to 3.0) every German till can write. It comes with
easy-bizz but is **optional**: nothing of it is active until the owner adds it.
It was made from [`dsfinvk-import`](../dsfinvk-import), which also archives
every single receipt.

## What it does

- Every 30 minutes it looks for new or changed ZIP files in one folder. The
  owner can also hand it single files; it then sees only those.
- Per closing (`cashpointclosing.csv`) it stores one `z_bon`, `source_ref`
  `<Z_KASSE_ID>/<Z_NR>`, with the takings by VAT rate and other movements
  (`businesscases.csv`) and the payments by type (`payment.csv`). The original
  holds these rows and, as `closing`, the `CashClosing` accounting books.
- **No data about customers or staff.** Single receipts are not read. The free
  text `GV_NAME`, which can name a person, is left out of what is stored.
- Discounts and surcharges (`Rabatt`, `Aufschlag`) count as takings at their
  VAT rate. Without `Z_BUCHUNGSTAG` the day of `Z_ERSTELLUNG` counts.
- What it leaves out is logged as a German sentence: a file that is no export,
  a damaged one, a closing that is incomplete. A closing that is there already
  with other amounts is refused by the app and stays as it was.
- The till and the files are never changed.

The cursor is the list of the files done (name, size, time), so an older export
copied into the folder later is read as well. A file that cannot be opened yet
is tried again the next time.

## Test

```sh
easy-bizz-ext test examples/extensions/till-closings
python3 -I examples/extensions/till-closings/make_fixtures.py   # rebuilds the fixture ZIPs
```

The fixtures are **synthetic**. The format's sources are listed in
[`dsfinvk-import`](../dsfinvk-import/README.md#sources).

## Known limits

- The export must be a ZIP; unpacked CSV files in the folder are not read.
- No real export of a particular till has been tried yet.
