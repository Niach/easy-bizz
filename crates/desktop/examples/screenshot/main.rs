//! Screenshots of the app's screens, drawn off screen: no window opens, no
//! display is needed, nobody's desktop is touched.
//!
//! ```text
//! cargo run -p easy-bizz-desktop --example screenshot -- \
//!     [--screen rechnungen|neue-rechnung|buchhaltung|einstellungen]  (default: all)
//!     [--theme light|dark]                                           (default: both)
//!     [--state demo|empty|error]                                     (default: demo)
//!     [--size 1200x800] [--out <folder or file.png>]                 (default: target/screenshots)
//! ```
//!
//! Needs Vulkan on Linux; Mesa's software driver will do.

mod demo;

use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;

use easy_bizz_desktop::backend::Backend;
use easy_bizz_desktop::router::Request;
use easy_bizz_desktop::screens::Screen;
use easy_bizz_desktop::theme::Appearance;
use easy_bizz_desktop::{icons, init, root};
use gpui::{HeadlessAppContext, Size, px, size};

use demo::Demo;

struct Args {
    screens: Vec<Screen>,
    themes: Vec<Appearance>,
    state: String,
    size: (u16, u16),
    out: PathBuf,
}

fn args() -> Result<Args, String> {
    let mut args = Args {
        screens: Screen::ALL.to_vec(),
        themes: vec![Appearance::Light, Appearance::Dark],
        state: "demo".into(),
        size: (1200, 800),
        out: "target/screenshots".into(),
    };
    let mut given = std::env::args().skip(1);
    while let Some(flag) = given.next() {
        let value = given.next().ok_or(format!("{flag} needs a value"))?;
        let unknown = || format!("{flag}: unknown value {value}");
        match flag.as_str() {
            "--screen" => args.screens = vec![Screen::from_id(&value).ok_or_else(unknown)?],
            "--theme" => {
                args.themes = match value.as_str() {
                    "light" => vec![Appearance::Light],
                    "dark" => vec![Appearance::Dark],
                    _ => return Err(unknown()),
                }
            }
            "--state" if ["demo", "empty", "error"].contains(&value.as_str()) => args.state = value,
            "--size" => {
                let parts = value.split_once('x').ok_or_else(unknown)?;
                let side = |s: &str| s.parse::<u16>().map_err(|_| unknown());
                args.size = (side(parts.0)?, side(parts.1)?);
            }
            "--out" => args.out = value.into(),
            _ => return Err(format!("unknown option {flag} {value}")),
        }
    }
    let single = args.screens.len() * args.themes.len() == 1;
    if args.out.extension().is_some() && !single {
        return Err("--out names one file: give --screen and --theme too".into());
    }
    Ok(args)
}

fn capture(screen: Screen, theme: Appearance, args: &Args) -> Result<PathBuf, String> {
    // Only the bundled fonts, so a picture is the same on every machine.
    let text = Arc::new(gpui_wgpu::CosmicTextSystem::new_without_system_fonts(
        "Inter",
    ));
    let mut cx = HeadlessAppContext::with_platform(
        text,
        Arc::new(icons::Assets),
        gpui_platform::current_headless_renderer,
    );
    cx.update(init);
    let backend: Arc<dyn Backend> = match args.state.as_str() {
        "empty" => Arc::new(Demo::empty()),
        _ => Arc::new(Demo::new()),
    };
    let window_size: Size<_> = size(px(args.size.0.into()), px(args.size.1.into()));
    let mut shell = None;
    let window = cx
        .open_window(window_size, |window, cx| {
            let (root, built) = root(backend, screen, theme, window, cx);
            shell = Some(built);
            root
        })
        .map_err(|e| format!("{e:#}"))?;
    let shell = shell.expect("the window was built");
    cx.run_until_parked();
    if args.state == "error" {
        cx.update(|cx| {
            shell.update(cx, |shell, cx| {
                let mut request = Request::new(Screen::Invoices, "importieren");
                request.paths = vec!["Urlaubsfoto.jpg".into()];
                shell.submit(request, cx);
            })
        });
    }
    // Layout settles over a few frames (measured texts, entrance motion).
    for _ in 0..4 {
        cx.run_until_parked();
        cx.advance_clock(std::time::Duration::from_millis(500));
        cx.update_window(window.into(), |_, window, cx| window.draw(cx).clear(cx))
            .map_err(|e| format!("{e:#}"))?;
    }
    let image = cx
        .capture_screenshot(window.into())
        .map_err(|e| format!("{e:#}"))?;

    let file = if args.out.extension().is_some() {
        args.out.clone()
    } else {
        let theme = if theme == Appearance::Dark {
            "dark"
        } else {
            "light"
        };
        let state = match args.state.as_str() {
            "demo" => String::new(),
            state => format!("-{state}"),
        };
        args.out.join(format!("{}{state}-{theme}.png", screen.id()))
    };
    if let Some(folder) = file.parent() {
        std::fs::create_dir_all(folder).map_err(|e| e.to_string())?;
    }
    image.save(&file).map_err(|e| e.to_string())?;
    Ok(file)
}

fn main() -> ExitCode {
    let shots = args().and_then(|args| {
        for &screen in &args.screens {
            for &theme in &args.themes {
                println!("{}", capture(screen, theme, &args)?.display());
            }
        }
        Ok(())
    });
    match shots {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}
