//! `easy-bizz-ext new <id>`: a package to start from.

use std::path::{Path, PathBuf};

use intake::manifest::{
    CredentialKind, CredentialSlot, FolderSlot, MailboxSlot, Manifest, Network, Sandbox, Trigger,
};
use serde_json::json;
use vault::TypeRegistry;

use crate::package::MANIFEST;

/// What the new extension declares.
#[derive(Debug, Clone)]
pub struct NewExtension {
    /// Reverse-domain id.
    pub id: String,
    /// Display name.
    pub name: String,
    /// Document types.
    pub produces: Vec<String>,
    /// The trigger.
    pub trigger: Trigger,
    /// Network origins.
    pub origins: Vec<String>,
    /// Credential slots.
    pub credentials: Vec<CredentialSlot>,
    /// Folder slots.
    pub folders: Vec<FolderSlot>,
    /// Mailbox slots.
    pub mailboxes: Vec<MailboxSlot>,
}

/// Parses `manual`, `schedule:<minutes>` or `push:<path>`.
pub fn parse_trigger(s: &str) -> Result<Trigger, String> {
    match s.split_once(':') {
        None if s == "manual" => Ok(Trigger::Manual),
        Some(("schedule", m)) => m
            .parse()
            .map(|every_minutes| Trigger::Schedule { every_minutes })
            .map_err(|_| format!("schedule:{m}: minutes must be a number")),
        Some(("push", p)) => Ok(Trigger::Push { path: p.into() }),
        _ => Err(format!(
            "{s}: use manual, schedule:<minutes> or push:<path>"
        )),
    }
}

/// Parses `id:kind[:label]` (kind: api_key, username, password,
/// oauth_token, certificate).
pub fn parse_credential(s: &str) -> Result<CredentialSlot, String> {
    let mut parts = s.splitn(3, ':');
    let id = parts.next().unwrap_or_default().to_string();
    let kind = parts
        .next()
        .ok_or_else(|| format!("{s}: use id:kind[:label]"))?;
    let kind: CredentialKind = serde_json::from_value(json!(kind)).map_err(|_| {
        format!("{kind}: not one of api_key, username, password, oauth_token, certificate")
    })?;
    let label = parts
        .next()
        .map_or_else(|| id.replace('_', " "), str::to_string);
    Ok(CredentialSlot { id, label, kind })
}

/// Parses `id[:label]`.
#[must_use]
pub fn parse_folder(s: &str) -> FolderSlot {
    let (id, label) = s.split_once(':').unwrap_or((s, s));
    FolderSlot {
        id: id.into(),
        label: label.into(),
    }
}

/// Parses `id[:label]`.
#[must_use]
pub fn parse_mailbox(s: &str) -> MailboxSlot {
    let (id, label) = s.split_once(':').unwrap_or((s, s));
    MailboxSlot {
        id: id.into(),
        label: label.into(),
        origin: None,
    }
}

/// The credential slot of a kind, or the first one.
fn slot_of(n: &NewExtension, kind: CredentialKind, fallback: &str) -> String {
    n.credentials
        .iter()
        .find(|c| c.kind == kind)
        .map_or_else(|| fallback.to_string(), |c| c.id.clone())
}

fn script(n: &NewExtension) -> String {
    let doc_type = n.produces.first().cloned().unwrap_or_default();
    let mut s = format!(
        "// {name} ({id}): an easy-bizz intake extension.\n\
         // Host API: `easy-bizz-ext spec` (host-api.json). Test: `easy-bizz-ext test .`\n\
         \n\
         fn run(ctx) {{\n\
         \x20   let since = cursor_get() ?? \"\";\n\
         \x20   log(\"info\", `run ${{ctx.trigger}} at ${{ctx.now}}, since ${{since}}`);\n\
         \x20   let n = 0;\n",
        name = n.name,
        id = n.id
    );
    if let Some(f) = n.folders.first() {
        s.push_str(&format!(
            "\n\
             \x20   for file in hotfolder_list(\"{f}\") {{\n\
             \x20       if file.name <= since {{ continue; }}\n\
             \x20       let bytes = hotfolder_read(\"{f}\", file.name);\n\
             \x20       // TODO: read the file (csv_parse, zip_read, json_parse, xml_parse) and put each item.\n\
             \x20       let r = intake_put(#{{\n\
             \x20           type: \"{doc_type}\",\n\
             \x20           source_ref: sha256_hex(bytes),   // TODO: the source's own id of the item\n\
             \x20           original: bytes,\n\
             \x20           filename: file.name,\n\
             \x20           fields: #{{}}                     // TODO: the fields of {doc_type}\n\
             \x20       }});\n\
             \x20       n += 1;\n\
             \x20       cursor_set(file.name);\n\
             \x20   }}\n",
            f = f.id
        ));
    } else if let Some(b) = n.mailboxes.first() {
        s.push_str(&format!(
            "\n\
             \x20   let username = credential(\"{user}\");\n\
             \x20   let password = credential(\"{password}\");\n\
             \x20   let after = cursor_get();\n\
             \x20   loop {{\n\
             \x20       let r = imap_fetch(#{{ mailbox: \"{b}\", username: username, password: password, after: after }});\n\
             \x20       for m in r.messages {{\n\
             \x20           for a in m.attachments {{\n\
             \x20               // TODO: log what was skipped (m.skipped, a.skipped).\n\
             \x20               if a.bytes == () {{ continue; }}\n\
             \x20               intake_put(#{{\n\
             \x20                   type: \"{doc_type}\",\n\
             \x20                   source_ref: `${{m.id}}/${{sha256_hex(a.bytes)}}`,\n\
             \x20                   original: a.bytes,\n\
             \x20                   media_type: a.media_type,\n\
             \x20                   filename: a.filename,\n\
             \x20                   fields: #{{}}             // TODO: the fields of {doc_type}\n\
             \x20               }});\n\
             \x20               n += 1;\n\
             \x20           }}\n\
             \x20       }}\n\
             \x20       after = r.cursor;\n\
             \x20       cursor_set(after);\n\
             \x20       if !r.more {{ break; }}\n\
             \x20   }}\n",
            user = slot_of(n, CredentialKind::Username, "username"),
            password = slot_of(n, CredentialKind::Password, "password"),
            b = b.id
        ));
    } else if let Some(o) = n.origins.first() {
        let auth = n.credentials.first().map_or(String::new(), |c| {
            format!("\x20   let token = credential(\"{}\");\n", c.id)
        });
        let header = if auth.is_empty() {
            String::new()
        } else {
            " authorization: \"Bearer \" + token,".into()
        };
        s.push_str(&format!(
            "\n{auth}\
             \x20   // TODO: the vendor's endpoint and paging.\n\
             \x20   let r = http_fetch(#{{ url: \"{o}/TODO?since=\" + since, headers: #{{{header} accept: \"application/json\" }} }});\n\
             \x20   if r.status != 200 {{ throw #{{ kind: \"http\", message: `status ${{r.status}}` }}; }}\n\
             \x20   for item in json_parse(r.text) {{\n\
             \x20       intake_put(#{{\n\
             \x20           type: \"{doc_type}\",\n\
             \x20           source_ref: `${{item.id}}`,      // TODO: the source's own id of the item\n\
             \x20           original: json_encode(item),\n\
             \x20           media_type: \"application/json\",\n\
             \x20           fields: #{{}}                     // TODO: the fields of {doc_type}\n\
             \x20       }});\n\
             \x20       n += 1;\n\
             \x20       cursor_set(`${{item.id}}`);\n\
             \x20   }}\n"
        ));
    } else {
        s.push_str("    // TODO: fetch items and intake_put each.\n");
    }
    s.push_str("    #{ puts: n }\n}\n");
    s
}

/// Writes a new package to `<parent>/<id>/` and returns its directory.
pub fn create(parent: &Path, n: &NewExtension) -> Result<PathBuf, String> {
    let m = Manifest {
        schema: Some("https://github.com/Niach/easy-bizz/schema/intake/extension/v1".into()),
        id: n.id.clone(),
        name: n.name.clone(),
        version: "0.1.0".into(),
        description: Some("TODO: one or two sentences for the person installing it.".into()),
        bundled: false,
        produces: n.produces.clone(),
        trigger: n.trigger.clone(),
        network: (!n.origins.is_empty()).then(|| Network {
            origins: n.origins.clone(),
        }),
        files: !n.folders.is_empty(),
        credentials: n.credentials.clone(),
        folders: n.folders.clone(),
        mailboxes: n.mailboxes.clone(),
        sandbox: Sandbox {
            runtime: intake::manifest::Runtime::Rhai,
            entry: Some("main.rhai".into()),
        },
    };
    m.check(&TypeRegistry::builtin())
        .map_err(|e| e.to_string())?;
    let dir = parent.join(&n.id);
    if dir.exists() {
        return Err(format!("{} exists", dir.display()));
    }
    let fx = dir.join("fixtures");
    let w =
        |p: PathBuf, s: String| std::fs::write(&p, s).map_err(|e| format!("{}: {e}", p.display()));
    let mk = |p: PathBuf| std::fs::create_dir_all(&p).map_err(|e| format!("{}: {e}", p.display()));
    mk(fx.clone())?;
    w(
        dir.join(MANIFEST),
        serde_json::to_string_pretty(&m).unwrap_or_default() + "\n",
    )?;
    w(dir.join("main.rhai"), script(n))?;
    w(
        fx.join("context.json"),
        serde_json::to_string_pretty(&json!({ "now": crate::conformance::DEFAULT_NOW }))
            .unwrap_or_default()
            + "\n",
    )?;
    w(fx.join("expected.json"), "{\n  \"puts\": 1\n}\n".into())?;
    if !n.credentials.is_empty() {
        let creds: serde_json::Map<String, serde_json::Value> = n
            .credentials
            .iter()
            .map(|c| (c.id.clone(), json!(format!("test-{}", c.id))))
            .collect();
        w(
            fx.join("credentials.json"),
            serde_json::to_string_pretty(&creds).unwrap_or_default() + "\n",
        )?;
    }
    if let Some(o) = n.origins.first() {
        mk(fx.join("http"))?;
        let mut headers = serde_json::Map::new();
        if let Some(c) = n.credentials.first() {
            headers.insert(
                "authorization".into(),
                json!(format!("Bearer {{{{credential:{}}}}}", c.id)),
            );
        }
        w(
            fx.join("http").join("001-items.json"),
            serde_json::to_string_pretty(&json!({
                "request": { "method": "GET", "url": format!("{o}/TODO?since="), "headers": headers },
                "response": { "status": 200, "json": [ { "id": "TODO-1" } ] }
            }))
            .unwrap_or_default()
                + "\n",
        )?;
    }
    if !n.mailboxes.is_empty() {
        mk(fx.join("imap"))?;
    }
    for b in &n.mailboxes {
        w(
            fx.join("imap").join(format!("{}.json", b.id)),
            serde_json::to_string_pretty(&json!({
                "messages": [{
                    "uid": 1,
                    "subject": "TODO",
                    "attachments": [{ "filename": "TODO.xml", "text": "<TODO/>" }]
                }]
            }))
            .unwrap_or_default()
                + "\n",
        )?;
    }
    for f in &n.folders {
        mk(fx.join("hotfolder").join(&f.id))?;
    }
    w(
        dir.join("README.md"),
        format!(
            "# {name}\n\n`{id}`: TODO what it imports, from where.\n\n\
             ## Set up (for the person)\n\n{setup}\n\
             ## Test\n\n```sh\neasy-bizz-ext test .\n```\n\n\
             Fixtures are synthetic. Sources: TODO (vendor documentation URLs).\n",
            name = n.name,
            id = n.id,
            setup = setup_lines(&m)
        ),
    )?;
    Ok(dir)
}

/// What the person sets up in easy-bizz after installing.
#[must_use]
pub fn setup_lines(m: &Manifest) -> String {
    let mut s = String::new();
    for c in &m.credentials {
        s.push_str(&format!(
            "- Credential **{}** (`{}`, {:?}): enter it in easy-bizz, Settings → Extensions → {} (stored sealed in the vault's keys port; never paste it into a chat).\n",
            c.label, c.id, c.kind, m.name
        ));
    }
    for f in &m.folders {
        s.push_str(&format!(
            "- Folder **{}** (`{}`): pick the directory in easy-bizz, Settings → Extensions → {}.\n",
            f.label, f.id, m.name
        ));
    }
    for b in &m.mailboxes {
        let server = b.origin.as_ref().map_or_else(
            || "the mail server (IMAP over TLS, usually port 993) and the folder".to_string(),
            |o| format!("the folder on {o}"),
        );
        s.push_str(&format!(
            "- Mailbox **{}** (`{}`): enter {server} in easy-bizz, Settings → Extensions → {}. Nothing in the mailbox is changed.\n",
            b.label, b.id, m.name
        ));
    }
    if s.is_empty() {
        s.push_str("- Nothing to set up.\n");
    }
    s
}
