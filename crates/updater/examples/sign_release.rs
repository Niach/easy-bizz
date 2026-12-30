//! Signs the made-up releases of `packaging/update-test`, with a key that is
//! made for one run. The real key is never near this.
//!
//! ```text
//! sign_release key <secret file>            prints the public key
//! sign_release sign <secret file> <file>    prints the signature
//! ```

use std::error::Error;
use std::fs;

use minisign::{KeyAlgorithm, KeyPair, SecretKeyBox};

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match args[..] {
        ["key", secret] => {
            let keys = KeyPair::generate_unencrypted_keypair(KeyAlgorithm::Ed25519)?;
            fs::write(secret, keys.sk.to_box(None)?.to_string())?;
            println!("{}", keys.pk.to_base64());
        }
        ["sign", secret, file] => {
            let secret = SecretKeyBox::from_string(&fs::read_to_string(secret)?)?;
            let secret = secret.into_unencrypted_secret_key()?;
            let data = fs::File::open(file)?;
            print!(
                "{}",
                minisign::sign(None, &secret, data, None, None)?.to_string()
            );
        }
        _ => return Err("sign_release key <secret file> | sign <secret file> <file>".into()),
    }
    Ok(())
}
