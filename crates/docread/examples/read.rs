//! `cargo run -p docread --example read -- [-t] file.pdf`: what a PDF says
//! and what it seems to mean.

fn main() {
    let mut show = false;
    for path in std::env::args().skip(1) {
        if path == "-t" {
            show = true;
            continue;
        }
        let start = std::time::Instant::now();
        match docread::read(std::fs::read(&path).unwrap()) {
            Ok(d) => {
                for p in d.pages.iter().filter(|_| show) {
                    println!("--- {:?} turn {} slope {:.4}", p.source, p.turn, p.slope);
                    for l in &p.lines {
                        let a = l.area();
                        println!("{:.2} {:.3} {:.3}  {}", l.confidence, a.x, a.y, l.text());
                    }
                }
                let s = docread::suggest(&d, &docread::Known::default());
                println!("== {path} in {:?}", start.elapsed());
                let json = serde_json::to_value(&s).unwrap();
                for (name, v) in json.as_object().unwrap() {
                    match v.get("value") {
                        Some(value) => println!("{name:12} {value} sure={}", v["sure"]),
                        None => println!("{name:12} {v}"),
                    }
                }
            }
            Err(e) => println!("== {path}: {e}"),
        }
    }
}
