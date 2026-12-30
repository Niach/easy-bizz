//! The card for new versions of easy-bizz, in the settings.

use chrono::Local;
use serde_json::json;

use super::extensions::moment;
use crate::backend::{
    Backend, LastLook, News, Result, UpdateProblem as Why, Updates, Version, release_page,
};
use crate::lang::t;
use crate::router::{Notice, Request, Tone, Update};
use crate::tr;

/// Installs what is ready, now.
pub const UPDATE: &str = "aktualisieren";
/// Shows the page of the version that a person has to install.
pub const DOWNLOAD: &str = "herunterladen";

/// Follows the press, once the card says so.
pub(super) const LOOK: &str = "updates-holen";

/// The card as it is now.
pub(super) fn show(backend: &dyn Backend, update: Update) -> Update {
    let Some(updates) = backend.updates() else {
        return update.set("/updates/there", false);
    };
    let (line, button) = said(&updates);
    update.set(
        "/updates",
        json!({
            "there": true,
            "on": updates.on,
            "line": line,
            "button": button,
        }),
    )
}

/// The state in words, and what the button does about it.
fn said(updates: &Updates) -> (String, &'static str) {
    if let Some(version) = updates.by_hand() {
        return (tr!("Version {} ist erschienen.", version), "laden");
    }
    if let Some(version) = updates.ready {
        return (tr!("Version {} ist bereit.", version), "jetzt");
    }
    let own = updates.own;
    let line = match &updates.last {
        None => tr!("Version {}", own),
        Some((at, look)) => {
            let when = moment(*at, Local::now().date_naive());
            match look {
                LastLook::Fine(_) => tr!("Version {} · Aktuell · Geprüft {}", own, when),
                LastLook::Offline => tr!("Version {} · Keine Verbindung {}", own, when),
                LastLook::Untrusted => {
                    t("Die neue Version war beschädigt und wurde nicht installiert.").into()
                }
                LastLook::Disk => t("Für die neue Version fehlt Speicherplatz.").into(),
            }
        }
    };
    (line, "suchen")
}

pub(super) fn look(_: &dyn Backend, _: &Request) -> Result<Update> {
    let update = Update::new().set("/updates/line", t("Wird gesucht …"));
    Ok(update.then(LOOK))
}

pub(super) fn look_now(backend: &dyn Backend, _: &Request) -> Result<Update> {
    backend.look_for_update()?;
    Ok(show(backend, Update::new()))
}

pub(super) fn switch(backend: &dyn Backend, _: &Request) -> Result<Update> {
    if let Some(updates) = backend.updates() {
        backend.set_updates(!updates.on)?;
    }
    Ok(show(backend, Update::new()))
}

pub(super) fn update_now(_: &dyn Backend, _: &Request) -> Result<Update> {
    Ok(Update::new().leave())
}

pub(super) fn download(backend: &dyn Backend, _: &Request) -> Result<Update> {
    let version = backend.updates().and_then(|u| u.by_hand());
    Ok(match version {
        Some(version) => Update::new().browse(release_page(version)),
        None => Update::new(),
    })
}

/// How the last update went.
pub fn news(news: News, own: Version) -> Notice {
    let stays = || tr!("Sie können mit Version {} weiterarbeiten.", own);
    let failed = |version| {
        tr!(
            "Das Update auf {} ist fehlgeschlagen. Ihre Daten sind unverändert.",
            version
        )
    };
    let (tone, title, detail) = match news {
        News::Updated(version) => (
            Tone::Done,
            t("easy-bizz wurde aktualisiert.").into(),
            tr!("Sie arbeiten jetzt mit Version {}.", version),
        ),
        News::Failed(_, Why::Room) => (
            Tone::Warning,
            t("Für das Update fehlt Speicherplatz.").into(),
            t("easy-bizz legt vorher eine Kopie Ihrer Daten an.").into(),
        ),
        News::Failed(version, Why::Start | Why::Data | Why::Install) => {
            (Tone::Warning, stays(), failed(version))
        }
    };
    Notice {
        tone,
        title,
        detail,
        action: None,
    }
}
