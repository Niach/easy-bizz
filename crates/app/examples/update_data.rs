//! Made-up data for `packaging/update-test`, with its key in the key store of
//! the computer, as the app does it.
//!
//! ```text
//! update_data create <folder>    data of a company, with a few documents
//! update_data count <folder>     checks all of it and prints how many
//! ```

use std::error::Error;
use std::path::Path;

use easy_bizz_app::{Company, Filter, OsKeyStore, Settings, Workspace};

const DOCUMENTS: usize = 40;

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match args[..] {
        ["create", folder] => {
            let mut ws = Workspace::create(Path::new(folder), &OsKeyStore)?;
            ws.set_settings(Settings {
                company: Company {
                    name: "Blumen Beispiel".into(),
                    street: "Musterweg 1".into(),
                    post_code: "10115".into(),
                    city: "Berlin".into(),
                    vat_id: "DE123456789".into(),
                    iban: "DE02120300000000202051".into(),
                    contact_name: "Laden".into(),
                    phone: "030 1234567".into(),
                    email: "laden@example.org".into(),
                    ..Company::default()
                },
                ..Settings::default()
            })?;
            for i in 0..DOCUMENTS {
                let pdf = format!("%PDF-1.4\nsynthetic {i}\n%%EOF\n");
                ws.import_bytes(&format!("{i}.pdf"), pdf.into_bytes())?;
            }
        }
        ["count", folder] => {
            let ws = Workspace::open(Path::new(folder), &OsKeyStore)?;
            ws.verify()?;
            println!("{}", ws.invoices(&Filter::default()).len());
        }
        _ => return Err("update_data create <folder> | count <folder>".into()),
    }
    Ok(())
}
